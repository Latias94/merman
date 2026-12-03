//! Widths of the host, the available content box, and the painted drawing.

use crate::work::{LayoutResult, Work};
use crate::{Graph, LayoutError, LayoutOutput, PackingPolicy, WidthPolicy};

#[derive(Clone, Copy)]
pub(super) struct HostWidth(f64);

impl HostWidth {
    pub(super) fn below(self, breakpoint: Self) -> bool {
        self.0 < breakpoint.0
    }

    pub(super) fn breakpoint(value: f64) -> Self {
        Self(value)
    }
}

#[derive(Clone, Copy)]
pub(super) struct ContentBudget(f64);

impl ContentBudget {
    pub(super) fn new(width: f64) -> Self {
        Self(width)
    }

    pub(super) fn get(self) -> f64 {
        self.0
    }

    pub(super) fn packing(self) -> PackingPolicy {
        PackingPolicy::FitWidth { max_width: self.0 }
    }

    pub(super) fn fits(self, width: PaintedWidth) -> bool {
        width.0 <= self.0
    }

    pub(super) fn keeps_editor_fit(self, reference: PaintedWidth, current: PaintedWidth) -> bool {
        reference.0 <= self.0.max(current.0)
    }

    // The public FitWidth variant predates host widths and stores only the one number.
    pub(super) fn legacy_host(self) -> HostWidth {
        HostWidth(self.0)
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

impl WidthPolicy {
    /// Fit the painted content into its budget, but judge a direction change at the host width.
    pub fn fit_width_for_host(
        host_width: f64,
        content_budget: f64,
        allow_turn: bool,
        turn_breakpoint: f64,
        fold_wide_ranks: bool,
    ) -> Self {
        let host = HostWidth(host_width);
        let budget = ContentBudget::new(content_budget);
        Self::FitWidth {
            max_width: budget.get(),
            allow_turn: allow_turn && host.below(HostWidth::breakpoint(turn_breakpoint)),
            turn_breakpoint,
            fold_wide_ranks,
        }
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
