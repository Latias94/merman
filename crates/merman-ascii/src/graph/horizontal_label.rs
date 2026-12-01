use super::model::GraphEdgeMarker;
use crate::options::{AsciiCharset, GraphLayoutPolicy};
use crate::text::display_width_with_profile;

/// The direct horizontal route puts both endpoint markers in the inter-node gap.
/// Before port selection, allow for either orientation of a relation marker.
#[derive(Debug, Clone, Copy)]
pub(super) struct HorizontalLabelPadding {
    source_marker_cells: usize,
    target_marker_cells: usize,
}

impl HorizontalLabelPadding {
    pub(super) fn new(
        source: GraphEdgeMarker,
        target: GraphEdgeMarker,
        policy: &GraphLayoutPolicy,
    ) -> Self {
        Self {
            source_marker_cells: horizontal_marker_cells(source, policy),
            target_marker_cells: horizontal_marker_cells(target, policy),
        }
    }

    pub(super) fn marker_cells(self) -> usize {
        self.source_marker_cells + self.target_marker_cells
    }

    pub(super) fn gap_cells(self) -> usize {
        // Keep two visible stroke cells on each side of an inline label.
        2 * 2 + self.marker_cells()
    }
}

fn horizontal_marker_cells(marker: GraphEdgeMarker, policy: &GraphLayoutPolicy) -> usize {
    let Some(glyphs) = marker.glyphs(policy.structural_charset == AsciiCharset::Unicode) else {
        return usize::from(marker != GraphEdgeMarker::Open);
    };
    display_width_with_profile(glyphs.left, policy.terminal_width_profile).max(
        display_width_with_profile(glyphs.right, policy.terminal_width_profile),
    )
}
