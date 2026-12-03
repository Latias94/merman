//! Widths of the host, the available content box, and the painted drawing.

use crate::work::{LayoutResult, Work};
use crate::{ComponentPacking, Graph, LayoutError, LayoutOutput};

#[derive(Clone, Copy)]
pub(super) struct ContentBudget(f64);

impl ContentBudget {
    pub(super) fn new(width: f64) -> Self {
        Self(width)
    }

    pub(super) fn get(self) -> f64 {
        self.0
    }

    pub(super) fn packing(self) -> ComponentPacking {
        ComponentPacking::FitWidth { max_width: self.0 }
    }

    pub(super) fn fits(self, width: PaintedWidth) -> bool {
        width.0 <= self.0
    }

    pub(super) fn keeps_editor_fit(self, reference: PaintedWidth, current: PaintedWidth) -> bool {
        reference.0 <= self.0.max(current.0)
    }
}

#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(super) struct PaintedWidth(f64);

impl PaintedWidth {
    pub(super) fn new(width: f64) -> Self {
        Self(width)
    }

    pub(super) fn get(self) -> f64 {
        self.0
    }

    pub(super) fn total_cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0.total_cmp(&other.0)
    }
}

pub(super) fn painted_width(
    graph: &Graph,
    drawing: &LayoutOutput,
    work: &mut Work<'_>,
) -> LayoutResult<PaintedWidth> {
    let outsets = &graph.fit_width_node_outsets;
    if outsets.is_empty() {
        return Ok(PaintedWidth(drawing.bounds.width));
    }
    work.charge(outsets.len())?;
    let width = crate::geom::width_with_node_outsets(drawing.bounds.width, &drawing.nodes, outsets);
    if width.is_finite() {
        Ok(PaintedWidth(width))
    } else {
        Err(LayoutError::Precision("non-finite painted layout width"))
    }
}
