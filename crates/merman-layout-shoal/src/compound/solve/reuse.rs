use crate::flat::{self, Expanded, LevelOrder};
use crate::work::{LayoutResult, Work};
use crate::{Graph, LayoutDetail, LayoutOutput, Options};

#[derive(Default)]
pub(in crate::compound) struct LeafOrder {
    level: Option<(usize, LevelOrder)>,
    pub(in crate::compound) shared_work: usize,
}

impl LeafOrder {
    pub(super) fn body_width(
        &mut self,
        id: usize,
        graph: &Graph,
        options: &Options,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<f64>> {
        let mut retained = LevelOrder::default();
        let width = retained.body_width(graph, options, expanded, work)?;
        if width.is_some() {
            self.level = Some((id, retained));
        }
        Ok(width)
    }

    pub(super) fn draw(
        &mut self,
        id: usize,
        graph: &Graph,
        options: &Options,
        expanded: &mut Expanded,
        work: &mut Work<'_>,
    ) -> LayoutResult<LayoutOutput> {
        let Some((_, level)) = self.level.as_mut().filter(|(level, _)| *level == id) else {
            return flat::run_with_detail(graph, options, expanded, LayoutDetail::Geometry, work);
        };
        let (drawing, shared_work) = level.draw(graph, options, expanded, work)?;
        self.shared_work = shared_work;
        Ok(drawing)
    }
}
