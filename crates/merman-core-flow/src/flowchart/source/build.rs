use super::{
    Edge, EdgeAction, EdgeName, FlowNodeProvenance, Node, NodeAction, Result, StatementEvent,
    StatementReplay, Stmt,
};
use crate::flowchart::retained::RetainedMaterialization;
use merman_model::{OperationControl, OperationControlResult};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum EndpointKey<'ast> {
    Vertex(usize),
    Shadowed(&'ast str),
}

pub(super) struct FlowchartBuildState<'ast> {
    pub(super) nodes: Vec<Node<'ast>>,
    // Both passes visit vertices in source order, before activating the next
    // edge segment. None records a call shadowed at this exact prefix.
    pub(super) occurrence_slots: Vec<Option<usize>>,
    pub(super) node_index: HashMap<&'ast str, usize>,
    pub(super) edges: Vec<Edge<'ast>>,
    pub(super) shared_edge_labels: Vec<(usize, usize)>,
    pub(super) retained: RetainedMaterialization,
    pub(super) first_edge_indices: HashMap<EdgeName<'ast>, usize>,
    pub(super) subgraph_ids: HashSet<String>,
    edge_pair_counts: HashMap<[EndpointKey<'ast>; 2], usize>,
    index_edge_names: bool,
}

impl<'ast> FlowchartBuildState<'ast> {
    pub(super) fn new(subgraph_ids: HashSet<String>) -> Self {
        Self {
            nodes: Vec::new(),
            occurrence_slots: Vec::new(),
            node_index: HashMap::new(),
            edges: Vec::new(),
            shared_edge_labels: Vec::new(),
            retained: RetainedMaterialization::default(),
            first_edge_indices: HashMap::new(),
            subgraph_ids,
            edge_pair_counts: HashMap::new(),
            index_edge_names: true,
        }
    }

    pub(super) fn add_statements<Text: AsRef<str> + 'ast>(
        &mut self,
        ast: &'ast impl StatementReplay<Text>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<()>> {
        let arena = ast.arena();
        self.index_edge_names = ast.needs_edge_name_index(control)?;
        // Occurrences bound ordinary vertex definitions. Grouped edges can expand far
        // beyond the source, so reserve their lookup tables from the smaller count.
        let occurrences = arena.occurrences.len();
        let edge_hint = arena.edge_count.min(occurrences);
        let _ = self.occurrence_slots.try_reserve(occurrences);
        let _ = self.nodes.try_reserve(occurrences.div_ceil(2));
        let _ = self.node_index.try_reserve(occurrences.div_ceil(2));
        if self.index_edge_names {
            let _ = self.first_edge_indices.try_reserve(edge_hint);
        }
        let _ = self.edge_pair_counts.try_reserve(edge_hint);
        let _ = self.edges.try_reserve(arena.edge_count);
        let mut from_nodes = Vec::new();
        let mut to_nodes = Vec::new();
        for (visited, event) in ast.walk().enumerate() {
            if visited.is_multiple_of(128) {
                control.checkpoint()?;
            }
            let StatementEvent::Enter(stmt) = event else {
                continue;
            };

            match stmt {
                Stmt::Chain {
                    node_groups,
                    edge_segments,
                } => {
                    let mut node_groups = arena.node_groups(node_groups.clone());
                    let edge_segments = arena.edge_segments(edge_segments.clone());
                    let has_edges = !edge_segments.is_empty();
                    let mut from = node_groups.next().expect("chain has a first group");
                    self.reserve_group(from, has_edges, &mut from_nodes, control)?;
                    for (to, segment) in node_groups.zip(edge_segments) {
                        if let Some(label) = &segment.label {
                            let count = segment.edge_count();
                            if let Err(error) = self.retained.charge(count, label.text.len(), 0) {
                                return Ok(Err(error.to_owned()));
                            }
                            if count > 1 {
                                self.shared_edge_labels.push((self.edges.len(), count));
                            }
                        }
                        self.reserve_group(to, true, &mut to_nodes, control)?;
                        control.checkpoint()?;
                        let _ = self.edges.try_reserve(segment.edge_count());
                        for (edge_index, edge) in segment.edges(from, to).enumerate() {
                            if edge_index != 0 && edge_index % 128 == 0 {
                                control.checkpoint()?;
                            }
                            self.push_edge(
                                edge,
                                [
                                    from_nodes[edge_index / to.len()],
                                    to_nodes[edge_index % to.len()],
                                ],
                            );
                        }
                        std::mem::swap(&mut from_nodes, &mut to_nodes);
                        from = to;
                    }
                }
                Stmt::Node(index) => {
                    let id = arena.node(*index).id.as_ref();
                    let slot = self.reserve_occurrence(id, FlowNodeProvenance::Authored);
                    self.occurrence_slots.push(slot);
                }
                Stmt::ShapeData { target, .. } => {
                    let target = target.as_ref();
                    if !self
                        .first_edge_indices
                        .contains_key(&EdgeName::Authored(target))
                    {
                        self.reserve_node(target, FlowNodeProvenance::Authored);
                    }
                }
                Stmt::Style(style) => {
                    if !self
                        .first_edge_indices
                        .contains_key(&EdgeName::Authored(&style.target))
                    {
                        self.reserve_node(&style.target, FlowNodeProvenance::Authored);
                    }
                }
                Stmt::Subgraph(_) | Stmt::AccessibilityValue(_) => {}
                Stmt::Direction(_)
                | Stmt::ClassDef(_)
                | Stmt::ClassAssign(_)
                | Stmt::Click(_)
                | Stmt::LinkStyle(_) => {}
            }
        }
        control.checkpoint()?;
        Ok(Ok(()))
    }

    fn reserve_group(
        &mut self,
        nodes: &'ast [NodeAction<impl AsRef<str>>],
        has_edges: bool,
        slots: &mut Vec<Option<usize>>,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        slots.clear();
        for (index, node) in nodes.iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            let id = node.id.as_ref();

            let provenance = if has_edges && !node.is_explicit() && self.subgraph_ids.contains(id) {
                FlowNodeProvenance::SubgraphAnchor
            } else {
                FlowNodeProvenance::Authored
            };
            let slot = self.reserve_occurrence(id, provenance);
            self.occurrence_slots.push(slot);
            // A shadowed call can still reference a previously created endpoint.
            slots.push(slot.or_else(|| self.node_index.get(id).copied()));
        }
        Ok(())
    }

    fn reserve_occurrence(
        &mut self,
        id: &'ast str,
        provenance: FlowNodeProvenance,
    ) -> Option<usize> {
        if self.index_edge_names
            && self
                .first_edge_indices
                .contains_key(&EdgeName::Authored(id))
        {
            return None;
        }
        Some(self.reserve_node(id, provenance))
    }

    fn reserve_node(&mut self, id: &'ast str, provenance: FlowNodeProvenance) -> usize {
        let next = self.nodes.len();
        let idx = *self.node_index.entry(id).or_insert(next);
        if idx != next {
            if matches!(provenance, FlowNodeProvenance::Authored) {
                self.nodes[idx].provenance = FlowNodeProvenance::Authored;
            }
        } else {
            self.nodes.push(Node::new(Cow::Borrowed(id), provenance));
        }
        idx
    }

    fn push_edge(
        &mut self,
        edge: EdgeAction<'ast, impl AsRef<str>>,
        endpoint_nodes: [Option<usize>; 2],
    ) {
        let EdgeAction {
            from,
            to,
            id,
            link,
            label,
        } = edge;
        let pair = [from, to];
        let endpoints = std::array::from_fn(|index| {
            endpoint_nodes[index].map_or(EndpointKey::Shadowed(pair[index]), EndpointKey::Vertex)
        });
        let count = self.edge_pair_counts.entry(endpoints).or_default();
        let edge_index = self.edges.len();
        let generated = || EdgeName::Generated {
            from,
            to,
            counter: if *count == 0 { 0 } else { *count + 1 },
        };
        let (id, first_id_ordinal) =
            match id.map(|name| self.first_edge_indices.entry(EdgeName::Authored(name))) {
                Some(std::collections::hash_map::Entry::Vacant(entry)) => {
                    let id = *entry.key();
                    entry.insert(edge_index);
                    (id, edge_index)
                }
                _ => {
                    let id = generated();
                    let first = if self.index_edge_names {
                        *self.first_edge_indices.entry(id).or_insert(edge_index)
                    } else {
                        edge_index
                    };
                    (id, first)
                }
            };
        *count += 1;

        let link = super::LinkToken {
            end: link.end.as_ref(),
            start_marker: link.start_marker,
            end_marker: link.end_marker,
            stroke_kind: link.stroke_kind,
            visibility: link.visibility,
            length: link.length.min(10),
        };
        self.edges.push(Edge {
            from,
            to,
            endpoint_nodes,
            id,
            first_id_ordinal,
            link,
            label,
            style: Vec::new(),
            classes: Vec::new(),
            interpolate: None,
            animate: None,
            animation: None,
            step: None,
        });
    }
}

#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-swimlane")))]
mod tests {
    use super::super::tests::parse_ast;
    use super::*;

    #[test]
    fn single_large_chain_observes_cancellation_inside_node_projection() {
        let nodes = (0..256)
            .map(|index| format!("n{index}"))
            .collect::<Vec<_>>()
            .join(" & ");
        let source = format!("flowchart TB\n{nodes}\n");
        let ast = parse_ast(&source);
        let mut build = FlowchartBuildState::new(HashSet::new());
        let control = OperationControl::new();
        control.cancel_after_checkpoints(2);

        assert!(matches!(
            build.add_statements(&ast, &control),
            Err(merman_model::OperationCancelled { .. })
        ));
        assert!(build.nodes.len() < 256);
    }

    #[test]
    fn grouped_edge_projection_stops_at_the_same_pair_on_cancellation() {
        let targets = (0..65)
            .map(|index| format!("n{index}"))
            .collect::<Vec<_>>()
            .join(" & ");
        let source = format!("flowchart TB\na & b --> {targets}\n");
        let ast = parse_ast(&source);
        let mut build = FlowchartBuildState::new(HashSet::new());
        let control = OperationControl::new();
        // The statement, the two endpoint groups, and pair zero can proceed. Pair 128 cannot.
        control.cancel_after_checkpoints(4);

        assert!(build.add_statements(&ast, &control).is_err());
        assert_eq!(build.edges.len(), 128);
        let last = &build.edges[127];
        assert_eq!((last.from, last.to), ("b", "n62"));
    }

    #[test]
    fn grouped_edge_label_admission_precedes_cartesian_materialization() {
        let group = |prefix| {
            (0..22)
                .map(|index| format!("{prefix}{index}"))
                .collect::<Vec<_>>()
                .join(" & ")
        };
        let from = group("a");
        let to = group("b");
        let source = format!(
            "flowchart TB\n{from} -->|{}| {to}\n",
            "x".repeat(1024 * 1024)
        );
        let ast = parse_ast(&source);
        let mut build = FlowchartBuildState::new(HashSet::new());
        assert_eq!(
            build
                .add_statements(&ast, &OperationControl::new())
                .unwrap()
                .unwrap_err(),
            crate::flowchart::retained::LIMIT_ERROR
        );
        assert!(build.edges.is_empty());
    }

    #[test]
    fn grouped_edge_label_shares_raw_storage_and_all_projections() {
        use merman_model::config::MermaidConfig;
        use merman_model::families::flowchart::FlowchartLabelSourceOwner;

        let group = |prefix| {
            (0..22)
                .map(|index| format!("{prefix}{index}"))
                .collect::<Vec<_>>()
                .join(" & ")
        };
        let raw = "<b>雪 &amp; text</b><br>".repeat(64);
        let source = format!(
            "flowchart TB\n{} -->|{raw}| {}\nunlabeled --> endNode\n",
            group("a"),
            group("b")
        );
        let ast = parse_ast(&source);
        let mut build = FlowchartBuildState::new(HashSet::new());
        build
            .add_statements(&ast, &OperationControl::new())
            .unwrap()
            .unwrap();
        assert_eq!(build.shared_edge_labels, [(0, 484)]);
        let shared_label = build.edges[0].label.unwrap();
        assert!(build.edges[..484].iter().all(|edge| {
            edge.label
                .is_some_and(|label| std::ptr::eq(label, shared_label))
        }));
        let control = OperationControl::new();
        control.cancel_after_checkpoints(5_000);
        let model = ast
            .into_model(
                "flowchart-v2",
                &MermaidConfig::empty_object(),
                None,
                None,
                &control,
            )
            .unwrap()
            .unwrap();
        let first = &model.edges[0];
        let render_source = model.label_sources.edge_source(0);
        let svg_source = model
            .label_sources
            .svg_text_source(FlowchartLabelSourceOwner::Edge(0));
        assert!(svg_source.is_some());
        for (index, edge) in model.edges[..484].iter().enumerate() {
            assert_eq!(edge.from, format!("a{}", index / 22));
            assert_eq!(edge.to, format!("b{}", index % 22));
            assert_eq!(edge.label, first.label);
            assert_eq!(model.label_sources.edge_source(index), render_source);
            assert_eq!(
                model
                    .label_sources
                    .svg_text_source(FlowchartLabelSourceOwner::Edge(index)),
                svg_source
            );
        }
        assert_eq!(model.edges[484].label, None);
    }

    #[test]
    fn grouped_label_copy_checkpoints_across_labels_and_within_multibyte_text() {
        use super::super::{EdgeLabelProjection, LABEL_COPY_CHECKPOINT_BYTES};

        let projection = EdgeLabelProjection {
            label: Some("雪".repeat(LABEL_COPY_CHECKPOINT_BYTES / 6 + 1)),
            ..Default::default()
        };
        let control = OperationControl::new();
        let mut copy_budget = LABEL_COPY_CHECKPOINT_BYTES;
        control.cancel_after_checkpoints(0);
        let first = projection
            .copy_controlled(&mut copy_budget, &control)
            .unwrap();
        assert_eq!(first.label, projection.label);
        assert!(
            projection
                .copy_controlled(&mut copy_budget, &control)
                .is_err()
        );

        let control = OperationControl::new();
        let mut copy_budget = LABEL_COPY_CHECKPOINT_BYTES;
        let long = EdgeLabelProjection {
            label: Some("雪".repeat(LABEL_COPY_CHECKPOINT_BYTES)),
            ..Default::default()
        };
        let copied = long.copy_controlled(&mut copy_budget, &control).unwrap();
        assert_eq!(copied.label, long.label);
    }
}
