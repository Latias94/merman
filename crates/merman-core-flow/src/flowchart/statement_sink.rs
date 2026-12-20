use super::ast::{StatementArena, StatementListBuilder};
use super::{FlowchartAst, StatementEvent, Stmt, SubgraphBlock, SubgraphHeader};
use merman_model::{OperationControl, OperationControlResult, SourceSpan};

pub(super) struct FlowchartHeader {
    pub(super) keyword: String,
    pub(super) direction: Option<String>,
    pub(super) span: SourceSpan,
}

pub(super) trait StatementSink<Text, Label = String>: Default {
    type Output;

    fn open(&mut self, header: SubgraphHeader);
    fn close(
        &mut self,
        arena: &mut StatementArena<Text, Label>,
        control: &OperationControl,
    ) -> OperationControlResult<()>;
    fn push(
        &mut self,
        statement: Stmt<Text>,
        arena: &mut StatementArena<Text, Label>,
        control: &OperationControl,
    ) -> OperationControlResult<()>;
    fn finish(self, header: FlowchartHeader, arena: StatementArena<Text, Label>) -> Self::Output;
}

#[derive(Default)]
pub(super) struct AstSink {
    body: StatementListBuilder,
    frames: Vec<(SubgraphHeader, StatementListBuilder)>,
}

impl<Text> StatementSink<Text> for AstSink {
    type Output = FlowchartAst<Text>;

    fn open(&mut self, header: SubgraphHeader) {
        self.frames.push((header, std::mem::take(&mut self.body)));
    }

    fn close(
        &mut self,
        arena: &mut StatementArena<Text>,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        let (header, outer) = self.frames.pop().expect("open subgraph");
        let statements = std::mem::replace(&mut self.body, outer).finish();
        self.push(
            Stmt::Subgraph(SubgraphBlock { header, statements }),
            arena,
            control,
        )
    }

    fn push(
        &mut self,
        statement: Stmt<Text>,
        arena: &mut StatementArena<Text>,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        self.body.push(statement, arena, control)
    }

    fn finish(self, header: FlowchartHeader, statements: StatementArena<Text>) -> Self::Output {
        FlowchartAst {
            keyword: header.keyword,
            direction: header.direction,
            header_span: header.span,
            statements,
            root: self.body.finish(),
        }
    }
}

struct SubgraphClose {
    after_statements: usize,
    opening: usize,
}

/// Render-only sink. Forward group references require complete membership before semantic replay.
/// This tape retains grammar actions in execution order, without linked AST records or a walker
/// that reconstructs nested enter/exit events on each pass.
pub(super) struct RenderSink<Text> {
    statements: Vec<Stmt<Text>>,
    closes: Vec<SubgraphClose>,
    frames: Vec<usize>,
}

impl<Text> Default for RenderSink<Text> {
    fn default() -> Self {
        Self {
            statements: Vec::new(),
            closes: Vec::new(),
            frames: Vec::new(),
        }
    }
}

pub(super) struct RenderStatements<Text, Label> {
    pub(super) header: FlowchartHeader,
    arena: StatementArena<Text, Label>,
    statements: Vec<Stmt<Text>>,
    closes: Vec<SubgraphClose>,
}

impl<Text, Label> StatementSink<Text, Label> for RenderSink<Text> {
    type Output = RenderStatements<Text, Label>;

    fn open(&mut self, header: SubgraphHeader) {
        self.frames.push(self.statements.len());
        self.statements.push(Stmt::Subgraph(SubgraphBlock {
            header,
            statements: Default::default(),
        }));
    }

    fn close(
        &mut self,
        arena: &mut StatementArena<Text, Label>,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        arena.checkpoint(control)?;
        self.closes.push(SubgraphClose {
            after_statements: self.statements.len(),
            opening: self.frames.pop().expect("open subgraph"),
        });
        arena.checkpoint(control)
    }

    fn push(
        &mut self,
        statement: Stmt<Text>,
        arena: &mut StatementArena<Text, Label>,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        arena.checkpoint(control)?;
        self.statements.push(statement);
        arena.checkpoint(control)
    }

    fn finish(self, header: FlowchartHeader, arena: StatementArena<Text, Label>) -> Self::Output {
        RenderStatements {
            header,
            arena,
            statements: self.statements,
            closes: self.closes,
        }
    }
}

pub(super) trait StatementReplay<Text> {
    type Label: AsRef<str>;
    fn header(&self) -> (&str, Option<&str>, SourceSpan);
    fn arena(&self) -> &StatementArena<Text, Self::Label>;
    fn walk<'a>(&'a self) -> impl Iterator<Item = StatementEvent<'a, Text>> + 'a
    where
        Text: 'a;
    fn event_count(&self) -> usize;

    /// Whether replay must resolve edge names, including collisions in generated spellings.
    fn needs_edge_name_index(&self, _control: &OperationControl) -> OperationControlResult<bool> {
        Ok(true)
    }

    fn flat_statement_count(&self) -> Option<usize> {
        (self.arena().subgraph_count() == 0).then(|| self.event_count())
    }

    fn shape_data_free_checkpoint_count(&self) -> Option<usize> {
        self.arena()
            .shape_data_free_checkpoint_count(self.event_count())
    }
}

impl<Text> StatementReplay<Text> for FlowchartAst<Text> {
    type Label = String;
    fn header(&self) -> (&str, Option<&str>, SourceSpan) {
        (&self.keyword, self.direction.as_deref(), self.header_span)
    }

    fn arena(&self) -> &StatementArena<Text, Self::Label> {
        &self.statements
    }

    fn walk<'a>(&'a self) -> impl Iterator<Item = StatementEvent<'a, Text>> + 'a
    where
        Text: 'a,
    {
        self.walk()
    }

    fn event_count(&self) -> usize {
        self.statements.ast_event_count()
    }
}

impl<Text: AsRef<str>, Label: AsRef<str>> StatementReplay<Text> for RenderStatements<Text, Label> {
    type Label = Label;
    fn header(&self) -> (&str, Option<&str>, SourceSpan) {
        (
            &self.header.keyword,
            self.header.direction.as_deref(),
            self.header.span,
        )
    }

    fn arena(&self) -> &StatementArena<Text, Self::Label> {
        &self.arena
    }

    fn walk<'a>(&'a self) -> impl Iterator<Item = StatementEvent<'a, Text>> + 'a
    where
        Text: 'a,
    {
        let mut statements = self.statements.iter();
        let mut closes = self.closes.iter().peekable();
        let mut entered = 0;
        std::iter::from_fn(move || {
            if let Some(close) = closes.next_if(|close| close.after_statements == entered) {
                let Stmt::Subgraph(subgraph) = &self.statements[close.opening] else {
                    unreachable!("subgraph close refers to its opening statement");
                };
                // Multiple nested groups can close at the same statement position.
                return Some(StatementEvent::Exit(subgraph));
            }
            let statement = statements.next()?;
            entered += 1;
            Some(StatementEvent::Enter(statement))
        })
    }

    fn event_count(&self) -> usize {
        self.statements.len() + self.closes.len()
    }

    fn needs_edge_name_index(&self, control: &OperationControl) -> OperationControlResult<bool> {
        if !self.closes.is_empty() {
            return Ok(true);
        }
        // Only vertex calls can look up edge names in this statement subset. With
        // underscore-free endpoints these calls cannot name a generated edge, and
        // splitting a generated name at '_' uniquely recovers the pair and counter.
        for statements in self.statements.chunks(128) {
            control.checkpoint()?;
            if statements
                .iter()
                .any(|statement| !matches!(statement, Stmt::Node(_) | Stmt::Chain { .. }))
            {
                return Ok(true);
            }
        }
        // The parser already inspected every endpoint and edge name.
        if !control.has_scheduled_cancellation() {
            return Ok(self.arena.edge_name_risk);
        }
        // Preserve the original early exit for cancellation polling. A label by
        // itself is harmless; only ambiguous endpoints or named edges need the map.
        for nodes in self.arena.occurrences.chunks(128) {
            control.checkpoint()?;
            if nodes
                .iter()
                .any(|node| node.is_explicit() || node.id.as_ref().as_bytes().contains(&b'_'))
            {
                return Ok(self.arena.edge_name_risk);
            }
        }
        for edges in self.arena.segments.chunks(128) {
            control.checkpoint()?;
            if edges.iter().any(|edge| edge.id.is_some()) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
