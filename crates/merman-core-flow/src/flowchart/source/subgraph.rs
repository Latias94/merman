use super::{
    FlowSubGraph, StatementEvent, StatementReplay, Stmt, SubgraphBlock, TitleKind,
    is_ecmascript_trim_char, trim_flowdb_label_text,
};
use merman_model::families::flowchart::FlowDroppedSubgraphMember;
use merman_model::{OperationControl, OperationControlResult};
use std::collections::{HashMap, HashSet};

const EVENT_CHECKPOINT_INTERVAL: usize = 128;

#[derive(Debug, Clone)]
enum StatementItem {
    Id(String),
    Dir(String),
}

pub(super) struct SubgraphBuilder {
    sub_count: usize,
    pub(super) subgraphs: Vec<FlowSubGraph>,
    pub(super) declaration_owners: Vec<usize>,
    pub(super) dropped_subgraph_members: Vec<FlowDroppedSubgraphMember>,
    subgraph_index: HashMap<String, usize>,
    claimed_members: HashMap<String, usize>,
    visited: Vec<u32>,
    visit_generation: u32,
    ancestor_path: Vec<usize>,
    inherit_dir: bool,
    global_dir: Option<String>,
}

impl SubgraphBuilder {
    pub(super) fn new(inherit_dir: bool, global_dir: Option<String>) -> Self {
        Self {
            sub_count: 0,
            subgraphs: Vec::new(),
            declaration_owners: Vec::new(),
            dropped_subgraph_members: Vec::new(),
            subgraph_index: HashMap::new(),
            claimed_members: HashMap::new(),
            visited: Vec::new(),
            visit_generation: 0,
            ancestor_path: Vec::new(),
            inherit_dir,
            global_dir,
        }
    }

    pub(super) fn visit_statements<Text: AsRef<str>>(
        &mut self,
        ast: &impl StatementReplay<Text>,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        if let Some(statement_count) = ast.flat_statement_count() {
            // Preserve the cadence for root Enter events and the final checkpoint.
            for _ in (0..statement_count).step_by(EVENT_CHECKPOINT_INTERVAL) {
                control.checkpoint()?;
            }
            return control.checkpoint();
        }

        let mut stack: Vec<Vec<StatementItem>> = Vec::new();
        for (visited, event) in ast.walk().enumerate() {
            if visited.is_multiple_of(EVENT_CHECKPOINT_INTERVAL) {
                control.checkpoint()?;
            }
            match event {
                StatementEvent::Enter(Stmt::Subgraph(_)) => stack.push(Vec::new()),
                StatementEvent::Enter(stmt) => {
                    if let Some(items) = stack.last_mut() {
                        push_statement_items(items, ast, stmt, control)?;
                    }
                }
                StatementEvent::Exit(subgraph) => {
                    let items = stack.pop().unwrap_or_default();
                    let id = self.eval_subgraph_from_items(subgraph, items, control)?;
                    if let Some(parent) = stack.last_mut() {
                        parent.push(StatementItem::Id(id));
                    }
                }
            }
        }
        control.checkpoint()?;
        Ok(())
    }

    fn eval_subgraph_from_items(
        &mut self,
        sg: &SubgraphBlock,
        items: Vec<StatementItem>,
        control: &OperationControl,
    ) -> OperationControlResult<String> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut members: Vec<String> = Vec::new();
        let mut dir: Option<String> = None;
        let mut has_known_subgraph = false;

        for (index, item) in items.into_iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            match item {
                StatementItem::Dir(d) => dir = Some(d),
                StatementItem::Id(id) => {
                    if trim_flowdb_label_text(&id).is_empty() {
                        continue;
                    }
                    if seen.insert(id.clone()) {
                        has_known_subgraph |= self.subgraph_index.contains_key(&id);
                        members.push(id);
                    }
                }
            }
        }

        let has_explicit_dir = dir.is_some();
        let dir = dir.or_else(|| {
            if self.inherit_dir {
                self.global_dir.clone()
            } else {
                None
            }
        });

        let mut id: Option<String> = {
            let trimmed = trim_flowdb_label_text(&sg.header.raw_id);
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };

        // Mirror Mermaid `FlowDB.addSubGraph(...)`:
        // `if (_id === _title && /\\s/.exec(_title.text)) id = undefined;`
        //
        // The important nuance is that this checks the untrimmed title token (including any
        // extra whitespace that may have been captured into the header).
        if sg.header.id_equals_title && sg.header.raw_title.chars().any(is_ecmascript_trim_char) {
            id = None;
        }

        let id = id.unwrap_or_else(|| format!("subGraph{}", self.sub_count));
        let title = trim_flowdb_label_text(&sg.header.raw_title).to_string();
        let label_type = match sg.header.title_kind {
            TitleKind::Text => "text",
            TitleKind::String => "string",
            TitleKind::Markdown => "markdown",
        }
        .to_string();

        self.sub_count += 1;

        // Mermaid 12.1 keeps the first completed declaration as the single group owner.
        // Replay still visits every declaration, so retain its canonical owner separately.
        let owner = if let Some(&index) = self.subgraph_index.get(&id) {
            index
        } else {
            let index = self.subgraphs.len();
            self.subgraph_index.insert(id.clone(), index);
            self.subgraphs.push(FlowSubGraph {
                id: id.clone(),
                nodes: Vec::new(),
                title,
                classes: Vec::new(),
                styles: Vec::new(),
                dir,
                has_explicit_dir,
                label_type,
                metadata: None,
            });
            self.visited.push(0);
            index
        };
        has_known_subgraph |= seen.contains(&id);
        let mut nested_owners = HashMap::new();
        for (index, member) in members.into_iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            if member == id {
                continue;
            }
            if let Some(&previous_owner) = self.claimed_members.get(member.as_str()) {
                if previous_owner != owner
                    && !(has_known_subgraph
                        && self.is_nested_in(previous_owner, &seen, &mut nested_owners, control)?)
                {
                    self.dropped_subgraph_members
                        .push(FlowDroppedSubgraphMember {
                            node: member,
                            kept_by: self.subgraphs[previous_owner].id.clone(),
                            dropped_from: id.clone(),
                        });
                }
                continue;
            }
            self.subgraphs[owner].nodes.push(member.clone());
            self.claimed_members.insert(member, owner);
        }
        self.declaration_owners.push(owner);

        Ok(id)
    }

    fn is_nested_in(
        &mut self,
        owner: usize,
        ancestor_members: &HashSet<String>,
        nested_owners: &mut HashMap<usize, bool>,
        control: &OperationControl,
    ) -> OperationControlResult<bool> {
        if let Some(&nested) = nested_owners.get(&owner) {
            return Ok(nested);
        }
        self.visit_generation = self.visit_generation.wrapping_add(1);
        if self.visit_generation == 0 {
            for chunk in self.visited.chunks_mut(128) {
                control.checkpoint()?;
                chunk.fill(0);
            }
            self.visit_generation = 1;
        }
        self.ancestor_path.clear();
        let mut current = Some(owner);
        let mut nested = false;
        while let Some(index) = current {
            if self.ancestor_path.len().is_multiple_of(128) {
                control.checkpoint()?;
            }
            if let Some(&known) = nested_owners.get(&index) {
                nested = known;
                break;
            }
            if self.visited[index] == self.visit_generation {
                break;
            }
            self.visited[index] = self.visit_generation;
            self.ancestor_path.push(index);
            let id = self.subgraphs[index].id.as_str();
            if ancestor_members.contains(id) {
                nested = true;
                break;
            }
            current = self.claimed_members.get(id).copied();
        }
        for (index, &visited) in self.ancestor_path.iter().enumerate() {
            if (index + 1).is_multiple_of(128) {
                control.checkpoint()?;
            }
            nested_owners.insert(visited, nested);
        }
        Ok(nested)
    }
}

fn push_statement_items<Text: AsRef<str>>(
    out: &mut Vec<StatementItem>,
    ast: &impl StatementReplay<Text>,
    stmt: &Stmt<Text>,
    control: &OperationControl,
) -> OperationControlResult<()> {
    match stmt {
        Stmt::Chain {
            node_groups,
            edge_segments,
        } => {
            // Mermaid FlowDB's subgraph membership list is based on the Jison
            // `vertexStatement.nodes` shape, which prepends each later group while
            // preserving the order within each group (`a & b --> c & d` yields `[c, d, a, b]`).
            //
            // For node-only group statements (e.g. `A & B`), there are no edges and the list
            // preserves the input order.
            let groups = ast.arena().node_groups(node_groups.clone());
            if edge_segments.is_empty() {
                for (index, node) in groups.flatten().enumerate() {
                    if index % 128 == 0 {
                        control.checkpoint()?;
                    }
                    out.push(StatementItem::Id(node.id.as_ref().to_owned()));
                }
            } else {
                for (index, node) in groups.rev().flatten().enumerate() {
                    if index % 128 == 0 {
                        control.checkpoint()?;
                    }
                    out.push(StatementItem::Id(node.id.as_ref().to_owned()));
                }
            }
        }
        Stmt::Node(index) => out.push(StatementItem::Id(
            ast.arena().node(*index).id.as_ref().to_owned(),
        )),
        Stmt::AccessibilityValue(value) => out.push(StatementItem::Id(value.clone())),
        Stmt::Direction(d) => out.push(StatementItem::Dir(d.clone())),
        Stmt::ShapeData { target, .. } => out.push(StatementItem::Id(target.as_ref().to_owned())),
        Stmt::Subgraph(_)
        | Stmt::Style(_)
        | Stmt::ClassDef(_)
        | Stmt::ClassAssign(_)
        | Stmt::Click(_)
        | Stmt::LinkStyle(_) => {}
    }
    Ok(())
}

#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-swimlane")))]
pub(super) fn subgraphs_exist(subgraphs: &[FlowSubGraph], node_id: &str) -> bool {
    subgraphs
        .iter()
        .any(|sg| sg.nodes.iter().any(|n| n == node_id))
}

#[cfg(all(test, any(feature = "diagram-flowchart", feature = "diagram-swimlane")))]
mod tests {
    use super::super::tests::parse_ast;
    use super::*;

    #[test]
    fn subgraph_free_pass_replays_periodic_and_final_checkpoints() {
        use merman_model::{CancelReason, OperationCancelled, OperationPhase};

        let cancelled = OperationCancelled {
            phase: OperationPhase::Semantic,
            reason: CancelReason::Requested,
        };
        for (statements, checkpoints) in [(0, 1), (1, 2), (128, 2), (129, 3), (256, 3), (257, 4)] {
            let ast = parse_ast(&format!("flowchart TB\n{}", "A\n".repeat(statements)));
            assert_eq!(ast.flat_statement_count(), Some(statements));
            for budget in 0..=checkpoints {
                let control = OperationControl::new().for_phase(OperationPhase::Semantic);
                control.cancel_after_checkpoints(budget);
                let mut builder = SubgraphBuilder::new(false, None);
                let expected = if budget < checkpoints {
                    Err(cancelled)
                } else {
                    Ok(())
                };
                assert_eq!(builder.visit_statements(&ast, &control), expected);
                assert_eq!(control.checkpoint(), Err(cancelled));
                assert!(builder.subgraphs.is_empty());
                assert!(builder.declaration_owners.is_empty());
            }
        }
    }

    #[test]
    fn flowchart_claimed_members_equal_completed_canonical_membership() {
        let control = OperationControl::new();
        let mut builder = SubgraphBuilder::new(false, Some("TB".to_string()));
        for body in [
            "subgraph X\nX\nend\n",
            "subgraph owner\nX & A\nend\n",
            "subgraph X\nB\nend\n",
            "subgraph sibling\nX & A & B & C\nend\n",
        ] {
            let ast = parse_ast(&format!("flowchart TB\n{body}"));
            builder.visit_statements(&ast, &control).unwrap();
            let retained = builder
                .subgraphs
                .iter()
                .enumerate()
                .flat_map(|(index, subgraph)| {
                    subgraph.nodes.iter().cloned().map(move |id| (id, index))
                })
                .collect::<HashMap<_, _>>();
            assert_eq!(builder.claimed_members, retained);
        }
        assert_eq!(builder.subgraphs.len(), 3);
        assert_eq!(builder.declaration_owners, [0, 1, 0, 2]);
        assert_eq!(builder.subgraphs[0].nodes, ["B"]);
        assert_eq!(builder.subgraphs[1].nodes, ["X", "A"]);
        assert_eq!(builder.subgraphs[2].nodes, ["C"]);
    }

    #[test]
    fn flowchart_interrupted_membership_completion_keeps_only_retained_claims() {
        let nodes = (0..256)
            .map(|index| format!("n{index}"))
            .collect::<Vec<_>>()
            .join(" & ");
        let source = format!("flowchart TB\nsubgraph group\n{nodes}\nend\n");
        let ast = parse_ast(&source);
        let control = OperationControl::new();
        control.cancel_after_checkpoints(6);
        let mut builder = SubgraphBuilder::new(false, Some("TB".to_string()));
        assert!(matches!(
            builder.visit_statements(&ast, &control),
            Err(merman_model::OperationCancelled { .. })
        ));
        assert_eq!(builder.subgraphs.len(), 1);
        assert_eq!(builder.subgraphs[0].nodes.len(), 128);
        assert!(builder.declaration_owners.is_empty());
        assert_eq!(
            builder.claimed_members,
            builder.subgraphs[0]
                .nodes
                .iter()
                .cloned()
                .map(|id| (id, 0))
                .collect::<HashMap<_, _>>()
        );
    }

    #[test]
    fn flowchart_deep_subgraph_membership_short_circuits_and_memoizes_owners() {
        use std::fmt::Write;

        let mut source = String::from("flowchart TB\n");
        for depth in 0..2_000 {
            writeln!(source, "subgraph g{depth}").unwrap();
        }
        let members = (0..2_000)
            .map(|index| format!("x{index}"))
            .collect::<Vec<_>>()
            .join(" & ");
        writeln!(source, "{members}").unwrap();
        source.push_str(&"end\n".repeat(2_000));
        for sibling in 0..2_000 {
            write!(source, "subgraph sibling{sibling}\nx0\nend\n").unwrap();
        }
        write!(source, "subgraph parent\ng0 & {members}\nend\n").unwrap();
        let ast = parse_ast(&source);
        let control = OperationControl::new();
        control.cancel_after_checkpoints(11_000);
        let mut builder = SubgraphBuilder::new(false, None);
        builder.visit_statements(&ast, &control).unwrap();
        assert_eq!(builder.subgraphs.len(), 4_001);
        assert_eq!(builder.subgraphs[0].id, "g1999");
        assert_eq!(builder.subgraphs[0].nodes.len(), 2_000);
        assert_eq!(builder.claimed_members.get("x0"), Some(&0));
        assert_eq!(builder.subgraphs[4_000].nodes, ["g0"]);
        assert_eq!(builder.dropped_subgraph_members.len(), 2_000);
        for (index, dropped) in builder.dropped_subgraph_members.iter().enumerate() {
            assert_eq!(dropped.node, "x0");
            assert_eq!(dropped.kept_by, "g1999");
            assert_eq!(dropped.dropped_from, format!("sibling{index}"));
        }
        assert_eq!(builder.visit_generation, 1);
    }
}
