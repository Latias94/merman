use std::collections::HashMap;

use merman_model::families::block::BlockDiagramRenderModel;
use merman_render_core::{Error, Result, resources::OperationWorkMeter};

use super::{BlockNode, allocation_failed};

/// Borrowed node source fields for Block paint.
#[derive(Debug)]
pub struct BlockNodeSource<'a> {
    pub(crate) color_index: Option<usize>,
    pub(crate) ordinal: Option<usize>,
    pub label: &'a str,
    pub block_type: &'a str,
    pub(crate) classes: &'a [String],
}

impl<'a> BlockNodeSource<'a> {
    fn new(node: &'a BlockNode, color_index: Option<usize>, ordinal: Option<usize>) -> Self {
        Self {
            color_index,
            ordinal,
            label: &node.label,
            block_type: &node.block_type,
            classes: &node.classes,
        }
    }

    pub(super) fn for_record(
        model: &'a BlockDiagramRenderModel,
        record: usize,
        ordinal: Option<usize>,
    ) -> Self {
        Self::new(
            &model.blocks_flat[record],
            model.visuals.color_indices.get(record).copied().flatten(),
            ordinal,
        )
    }
}

/// Resolves edge endpoint names to the last visible record of that name.
pub fn resolve_block_node_sources<'a>(
    model: &'a BlockDiagramRenderModel,
    visible_records: &[usize],
    work: &OperationWorkMeter,
) -> Result<HashMap<&'a str, usize>> {
    work.charge(visible_records.len())?;
    let mut sources = HashMap::new();
    sources
        .try_reserve(visible_records.len())
        .map_err(allocation_failed)?;
    for &record in visible_records {
        let block = model.block(record).ok_or_else(|| Error::InvalidModel {
            message: format!("Block endpoint lookup references unknown record {record}"),
        })?;
        work.charge(block.id.len().div_ceil(64))?;
        sources.insert(block.id.as_str(), record);
    }
    Ok(sources)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::resources::RenderResourcePolicy;

    #[test]
    fn edge_names_select_the_last_visible_record_without_merging_node_labels() {
        let node = |id: &str, label: &str| BlockNode {
            id: id.into(),
            label: label.into(),
            ..Default::default()
        };
        let mut model = BlockDiagramRenderModel::default();
        model.blocks_flat = vec![
            node("A", "First"),
            node("A", "Second"),
            node("A", "Hidden"),
            node("B", "Other"),
        ];
        let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let sources = resolve_block_node_sources(&model, &[0, 1, 3], &work).unwrap();
        assert_eq!(sources["A"], 1);
        assert_eq!(sources["B"], 3);
        assert_eq!(BlockNodeSource::for_record(&model, 0, None).label, "First");
        assert_eq!(BlockNodeSource::for_record(&model, 1, None).label, "Second");
    }
}
