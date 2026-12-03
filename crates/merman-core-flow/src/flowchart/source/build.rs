use super::{
    Edge, EdgeAction, EdgeId, FlowNodeProvenance, FlowchartAst, Node, NodeAction, Result,
    StatementEvent, Stmt, TitleKind,
};
use crate::flowchart::retained::RetainedMaterialization;
use indexmap::{IndexMap, map::Entry};
use merman_model::{OperationControl, OperationControlResult};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;

pub(super) struct FlowchartBuildState<'ast> {
    pub(super) nodes: Vec<Node>,
    pub(super) node_index: HashMap<&'ast str, usize>,
    pub(super) edges: Vec<Edge<'ast>>,
    pub(super) shared_edge_labels: Vec<(usize, usize)>,
    pub(super) retained: RetainedMaterialization,
    pub(super) first_edge_indices: IndexMap<Cow<'ast, str>, usize>,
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
            first_edge_indices: IndexMap::new(),
            subgraph_ids,
            edge_pair_counts: HashMap::new(),
        }
    }

    pub(super) fn add_statements(
        &mut self,
        ast: &'ast FlowchartAst<impl AsRef<str>>,
        control: &OperationControl,
    ) -> OperationControlResult<Result<()>> {
        let edge_capacity = ast
            .statements
            .edge_count
            .min(ast.statements.occurrences.len());
        self.edges.reserve_exact(edge_capacity);
        self.first_edge_indices.reserve(edge_capacity);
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
                    let mut node_groups = ast.node_groups(node_groups.clone());
                    let edge_segments = ast.edge_segments(edge_segments.clone());
                    let has_edges = !edge_segments.is_empty();
                    let mut from = node_groups.next().expect("chain has a first group");
                    self.reserve_group(from, has_edges, control)?;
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
                        self.reserve_group(to, true, control)?;
                        for (edge_index, edge) in segment.edges(from, to).enumerate() {
                            if edge_index % 128 == 0 {
                                control.checkpoint()?;
                            }
                            self.push_edge(edge);
                        }
                        from = to;
                    }
                }
                Stmt::Node(index) => {
                    let id = ast.node(*index).id.as_ref();
                    if self.first_edge_indices.contains_key(id) {
                        continue;
                    }
                    self.reserve_node(id, FlowNodeProvenance::Authored);
                }
                Stmt::ShapeData { target, .. } => {
                    let target = target.as_ref();
                    if !self.first_edge_indices.contains_key(target) {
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
        nodes: &'ast [NodeAction<impl AsRef<str>>],
        has_edges: bool,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        for (index, node) in nodes.iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            let id = node.id.as_ref();
            if self.first_edge_indices.contains_key(id) {
                continue;
            }
            let provenance = if has_edges && !node.is_explicit() && self.subgraph_ids.contains(id) {
                FlowNodeProvenance::SubgraphAnchor
            } else {
                FlowNodeProvenance::Authored
            };
            self.reserve_node(id, provenance);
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
            seen: false,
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

    fn push_edge(&mut self, edge: EdgeAction<'ast, impl AsRef<str>>) {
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
        let (id, is_user_defined_id) = if id.is_some() {
            (EdgeId::FirstInIndex, true)
        } else {
            let counter = if *count == 0 { 0 } else { *count + 1 };
            let digits = counter.max(1).ilog10() as usize + 1;
            let mut id = String::with_capacity(4 + from.len() + to.len() + digits);
            write!(id, "L_{from}_{to}_{counter}").expect("writing to a String is infallible");
            let id = match self.first_edge_indices.entry(Cow::Owned(id)) {
                Entry::Vacant(entry) => {
                    entry.insert(edge_index);
                    EdgeId::FirstInIndex
                }
                Entry::Occupied(entry) => EdgeId::Duplicate(entry.key().as_ref().to_owned()),
            };
            (id, false)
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
            id,
            link,
            label,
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
