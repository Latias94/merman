use super::{
    Edge, EdgeAction, FlowNodeProvenance, FlowchartAst, Node, NodeAction, Result, StatementEvent,
    Stmt, TitleKind,
};
use crate::flowchart::retained::RetainedMaterialization;
use merman_model::{OperationControl, OperationControlResult};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet, hash_map::Entry};

pub(super) struct FlowchartBuildState<'ast> {
    pub(super) nodes: Vec<Node>,
    pub(super) node_index: HashMap<&'ast str, usize>,
    pub(super) edges: Vec<Edge>,
    pub(super) shared_edge_labels: Vec<(usize, usize)>,
    pub(super) retained: RetainedMaterialization,
    pub(super) first_edge_indices: HashMap<Cow<'ast, str>, usize>,
    pub(super) subgraph_ids: HashSet<String>,
    edge_pair_counts: HashMap<(&'ast str, &'ast str), usize>,
}

impl<'ast> FlowchartBuildState<'ast> {
    pub(super) fn new(subgraph_ids: HashSet<String>) -> Self {
        Self {
            nodes: Vec::new(),
            node_index: HashMap::new(),
            edges: Vec::new(),
            shared_edge_labels: Vec::new(),
            retained: RetainedMaterialization::default(),
            first_edge_indices: HashMap::new(),
            subgraph_ids,
            edge_pair_counts: HashMap::new(),
        }
    }

    pub(super) fn add_statements(
        &mut self,
        ast: &'ast FlowchartAst,
        control: &OperationControl,
    ) -> OperationControlResult<Result<()>> {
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
                    let has_edges = !edge_segments.is_empty();
                    if let Some(first_group) = node_groups.first() {
                        self.reserve_group(first_group, has_edges, control)?;
                    }
                    for (groups, segment) in node_groups.windows(2).zip(edge_segments) {
                        let from = &groups[0];
                        let to = &groups[1];
                        if let Some(label) = &segment.label {
                            let count = segment.edge_count();
                            if let Err(error) = self.retained.charge(count, label.text.len(), 0) {
                                return Ok(Err(error.to_owned()));
                            }
                            if count > 1 {
                                self.shared_edge_labels.push((self.edges.len(), count));
                            }
                        }
                        self.reserve_group(to, true, control)?;
                        for (edge_index, edge) in segment.edges(from, to).enumerate() {
                            if edge_index % 128 == 0 {
                                control.checkpoint()?;
                            }
                            self.push_edge(edge, edge_index == 0);
                        }
                    }
                }
                Stmt::Node(n) => {
                    if self.first_edge_indices.contains_key(n.id.as_str()) {
                        continue;
                    }
                    self.reserve_node(&n.id, FlowNodeProvenance::Authored);
                }
                Stmt::ShapeData { target, .. } => {
                    if !self.first_edge_indices.contains_key(target.as_str()) {
                        self.reserve_node(target, FlowNodeProvenance::Authored);
                    }
                }
                Stmt::Style(style) => {
                    if !self.first_edge_indices.contains_key(style.target.as_str()) {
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
        nodes: &'ast [NodeAction],
        has_edges: bool,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        for (index, node) in nodes.iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            if self.first_edge_indices.contains_key(node.id.as_str()) {
                continue;
            }
            let provenance =
                if has_edges && !node.is_explicit() && self.subgraph_ids.contains(&node.id) {
                    FlowNodeProvenance::SubgraphAnchor
                } else {
                    FlowNodeProvenance::Authored
                };
            self.reserve_node(&node.id, provenance);
        }
        Ok(())
    }

    fn reserve_node(&mut self, id: &'ast str, provenance: FlowNodeProvenance) {
        if let Some(&idx) = self.node_index.get(id) {
            if matches!(provenance, FlowNodeProvenance::Authored) {
                self.nodes[idx].provenance = FlowNodeProvenance::Authored;
            }
            return;
        }
        // Reserve identity and provenance only. The existing semantic traversal owns every
        // mutable definition, so an early metadata call cannot see a later label or shape.
        let idx = self.nodes.len();
        self.node_index.insert(id, idx);
        self.nodes.push(Node {
            id: id.to_string(),
            provenance,
            label: None,
            label_type: TitleKind::Text,
            shape: None,
            icon: None,
            form: None,
            pos: None,
            img: None,
            constraint: None,
            asset_width: None,
            asset_height: None,
            styles: Vec::new(),
            classes: Vec::new(),
            link: None,
            link_target: None,
            have_callback: false,
        });
    }

    fn push_edge(&mut self, edge: EdgeAction<'ast>, retain_label: bool) {
        let EdgeAction {
            from,
            to,
            id,
            link,
            label,
        } = edge;
        let count = self.edge_pair_counts.entry((from, to)).or_default();
        let edge_index = self.edges.len();
        let id = id.filter(
            |&id| match self.first_edge_indices.entry(Cow::Borrowed(id)) {
                Entry::Vacant(entry) => {
                    entry.insert(edge_index);
                    true
                }
                Entry::Occupied(_) => false,
            },
        );
        let (id, is_user_defined_id) = if let Some(id) = id {
            (id.to_owned(), true)
        } else {
            let counter = if *count == 0 { 0 } else { *count + 1 };
            let id = format!("L_{from}_{to}_{counter}");
            self.first_edge_indices
                .entry(Cow::Owned(id.clone()))
                .or_insert(edge_index);
            (id, false)
        };
        *count += 1;

        let mut link = link.clone();
        link.length = link.length.min(10);
        let (label, label_type) = label.map_or((None, TitleKind::Text), |label| {
            (retain_label.then(|| label.text.clone()), label.kind.clone())
        });
        self.edges.push(Edge {
            from: from.to_owned(),
            to: to.to_owned(),
            id: Some(id),
            link,
            label,
            label_type,
            style: Vec::new(),
            classes: Vec::new(),
            interpolate: None,
            is_user_defined_id,
            animate: None,
            animation: None,
            step: None,
        });
    }
}

#[cfg(test)]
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
        let ast = parse_ast(&format!("flowchart TB\na & b --> {targets}\n"));
        let mut build = FlowchartBuildState::new(HashSet::new());
        let control = OperationControl::new();
        // The statement, the two endpoint groups, and pair zero can proceed. Pair 128 cannot.
        control.cancel_after_checkpoints(4);

        assert!(build.add_statements(&ast, &control).is_err());
        assert_eq!(build.edges.len(), 128);
        let last = &build.edges[127];
        assert_eq!((last.from.as_str(), last.to.as_str()), ("b", "n62"));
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
        assert_eq!(
            build
                .edges
                .iter()
                .filter(|edge| edge.label.is_some())
                .count(),
            1
        );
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
