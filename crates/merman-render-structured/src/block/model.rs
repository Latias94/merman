use super::BlockShapeGeometry;
use merman_model::{OperationPhase, families::block::BlockDiagramRenderModel};
use merman_render_core::{
    Bounds, Error, LayoutEdge, LayoutNode, Result, resources::OperationWorkMeter,
};
use serde::{Deserialize, Serialize};
use std::hash::{DefaultHasher, Hash, Hasher};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockDiagramLayout {
    pub nodes: Vec<LayoutNode>,
    pub edges: Vec<LayoutEdge>,
    /// Prepared model `blocks_flat` indices aligned with `nodes` and `shape_geometries`.
    #[serde(skip)]
    pub node_records: Vec<usize>,
    /// Prepared model `edges` indices aligned with the visible layout edges.
    #[serde(skip)]
    pub edge_occurrences: Vec<usize>,
    #[serde(
        default,
        rename = "shapeGeometries",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub shape_geometries: Vec<BlockShapeGeometry>,
    pub bounds: Option<Bounds>,
}

#[doc(hidden)]
pub fn resolve_block_root(model: &BlockDiagramRenderModel) -> Option<usize> {
    let is_root = |block: &super::BlockNode| block.id == "root" && block.block_type == "composite";
    model
        .root
        .filter(|&index| model.block(index).is_some_and(is_root))
        .or_else(|| model.blocks_flat.iter().position(is_root))
}

pub(super) fn preparation_signature(
    model: &BlockDiagramRenderModel,
    layout: &BlockDiagramLayout,
    work: &OperationWorkMeter,
    phase: OperationPhase,
) -> Result<u64> {
    if layout.nodes.len() != layout.node_records.len()
        || layout.nodes.len() != layout.shape_geometries.len()
        || layout.edges.len() != layout.edge_occurrences.len()
    {
        return Err(Error::InvalidModel {
            message: "misaligned Block layout records".into(),
        });
    }
    let mut signature = DefaultHasher::new();
    let text = |words: &[&str], signature: &mut DefaultHasher| -> Result<()> {
        for word in words {
            work.charge_work(word.len().div_ceil(64), phase)?;
            word.hash(signature);
        }
        Ok(())
    };
    let texts = |words: &[String], signature: &mut DefaultHasher| -> Result<()> {
        work.charge_work(words.len(), phase)?;
        words.len().hash(signature);
        for word in words {
            text(&[word], signature)?;
        }
        Ok(())
    };

    model.root.hash(&mut signature);
    model.blocks_flat.len().hash(&mut signature);
    for block in &model.blocks_flat {
        work.charge_work(1usize.saturating_add(block.children.len()), phase)?;
        text(
            &[&block.id, &block.label, &block.block_type],
            &mut signature,
        )?;
        block.children.hash(&mut signature);
        block.columns.map(f64::to_bits).hash(&mut signature);
        block
            .width_in_columns
            .map(f64::to_bits)
            .hash(&mut signature);
        block.width.map(f64::to_bits).hash(&mut signature);
        texts(&block.classes, &mut signature)?;
        texts(&block.styles, &mut signature)?;
        texts(&block.directions, &mut signature)?;
    }
    work.charge_work(model.visuals.color_indices.len(), phase)?;
    model.visuals.color_indices.hash(&mut signature);
    model.class_defs.len().hash(&mut signature);
    for (key, class) in &model.class_defs {
        work.charge_work(1, phase)?;
        text(&[key, &class.id], &mut signature)?;
        texts(&class.styles, &mut signature)?;
        texts(&class.text_styles, &mut signature)?;
    }
    model.edges.len().hash(&mut signature);
    for edge in &model.edges {
        work.charge_work(1, phase)?;
        text(
            &[&edge.id, &edge.start, &edge.end, &edge.label],
            &mut signature,
        )?;
        for arrow_type in [&edge.arrow_type_start, &edge.arrow_type_end] {
            arrow_type.is_some().hash(&mut signature);
            if let Some(arrow_type) = arrow_type {
                text(&[arrow_type], &mut signature)?;
            }
        }
        edge.thickness.as_str().hash(&mut signature);
        edge.pattern.as_str().hash(&mut signature);
    }

    layout.node_records.len().hash(&mut signature);
    for ((&record, node), shape) in layout
        .node_records
        .iter()
        .zip(&layout.nodes)
        .zip(&layout.shape_geometries)
    {
        work.charge_work(1, phase)?;
        if model.block(record).is_none_or(|block| block.id != node.id) || node.id != shape.id {
            return Err(Error::InvalidModel {
                message: format!("Block layout node does not match record {record}"),
            });
        }
        record.hash(&mut signature);
        [node.x, node.y, node.width, node.height]
            .map(f64::to_bits)
            .hash(&mut signature);
        node.label_width.map(f64::to_bits).hash(&mut signature);
        node.label_height.map(f64::to_bits).hash(&mut signature);
        if let super::BlockShapeBoundary::Polygon { points, .. } = &shape.boundary {
            work.charge_work(points.len(), phase)?;
        }
        let (left, top, right, bottom) = shape.rendered_extents();
        [left, top, right, bottom]
            .map(f64::to_bits)
            .hash(&mut signature);
    }
    layout.edge_occurrences.len().hash(&mut signature);
    let mut previous = None;
    for (&occurrence, edge) in layout.edge_occurrences.iter().zip(&layout.edges) {
        work.charge_work(1, phase)?;
        if previous.is_some_and(|previous| previous >= occurrence)
            || model.edges.get(occurrence).is_none_or(|authored| {
                authored.id != edge.id || authored.start != edge.from || authored.end != edge.to
            })
        {
            return Err(Error::InvalidModel {
                message: format!("Block layout edge does not match occurrence {occurrence}"),
            });
        }
        previous = Some(occurrence);
        occurrence.hash(&mut signature);
    }
    Ok(signature.finish())
}
