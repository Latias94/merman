use merman_model::OperationPhase;
use merman_render_core::{
    Result,
    paint_scene::{SceneGroup, SceneItem, SceneRole},
    resources::OperationWorkMeter,
};

use super::{
    order::{PaintSpan, ProjectionOrder},
    reserve,
};

#[derive(Clone, Copy, Default)]
pub(super) struct NodeItemEnds {
    pub(super) foreground: usize,
    pub(super) depth: usize,
}

pub(super) struct GroupOffsets {
    pub(super) nodes: Vec<NodeItemEnds>,
    pub(super) captions: Vec<usize>,
    pub(super) titles: Vec<usize>,
}

impl GroupOffsets {
    pub(super) fn new(
        nodes: usize,
        edges: usize,
        clusters: usize,
        meter: &OperationWorkMeter,
    ) -> Result<Self> {
        fn starts<T: Default>(count: usize, meter: &OperationWorkMeter) -> Result<Vec<T>> {
            let mut offsets = Vec::new();
            let capacity = count
                .checked_add(1)
                .ok_or_else(|| meter.arithmetic_overflow())?;
            reserve(&mut offsets, capacity)?;
            offsets.push(T::default());
            Ok(offsets)
        }

        Ok(Self {
            nodes: starts(nodes, meter)?,
            captions: starts(edges, meter)?,
            titles: starts(clusters, meter)?,
        })
    }
}

pub(super) fn scene_group<'a>(role: SceneRole, items: &'a [SceneItem<'a>]) -> SceneGroup<'a> {
    SceneGroup {
        id: None,
        role,
        effects: None,
        items,
    }
}

pub(super) fn interleave_clusters<'a>(
    shells: &[SceneItem<'a>],
    titles: &[SceneItem<'a>],
    title_offsets: &[usize],
    meter: &OperationWorkMeter,
) -> Result<Vec<SceneItem<'a>>> {
    let count = shells
        .len()
        .checked_add(titles.len())
        .ok_or_else(|| meter.arithmetic_overflow())?;
    meter.charge_emit_work(count)?;
    let mut items = Vec::new();
    reserve(&mut items, count)?;
    for (index, (&shell, title_range)) in shells.iter().zip(title_offsets.windows(2)).enumerate() {
        if index.is_multiple_of(64) {
            meter.checkpoint(OperationPhase::Emit)?;
        }
        items.push(shell);
        items.extend_from_slice(&titles[title_range[0]..title_range[1]]);
    }
    Ok(items)
}

pub(super) struct LayerItems<'a> {
    pub(super) clusters: &'a [SceneItem<'a>],
    pub(super) titles: &'a [SceneItem<'a>],
    pub(super) edges: &'a [SceneItem<'a>],
    pub(super) captions: &'a [SceneItem<'a>],
    pub(super) depth: &'a [SceneItem<'a>],
    pub(super) nodes: &'a [SceneItem<'a>],
}

impl<'a> LayerItems<'a> {
    pub(super) fn grouped(
        self,
        order: &ProjectionOrder<'_>,
        offsets: &GroupOffsets,
        with_depth: bool,
        meter: &OperationWorkMeter,
    ) -> Result<Vec<SceneGroup<'a>>> {
        let mut groups = Vec::new();
        let mut push = |role, items: &'a [SceneItem<'a>]| -> Result<()> {
            if !items.is_empty() {
                reserve(&mut groups, 1)?;
                groups.push(scene_group(role, items));
            }
            Ok(())
        };
        if with_depth {
            for span in &order.spans {
                meter.charge_emit_work(1)?;
                match span {
                    PaintSpan::Root { clusters, .. } => {
                        push(SceneRole::Cluster, &self.clusters[clusters.clone()])?;
                    }
                    PaintSpan::Nodes(nodes) => {
                        let start = offsets.nodes[nodes.start].depth;
                        let end = offsets.nodes[nodes.end].depth;
                        push(SceneRole::Depth, &self.depth[start..end])?;
                    }
                }
            }
        }
        for span in &order.spans {
            meter.charge_emit_work(1)?;
            match span {
                PaintSpan::Root { clusters, edges } => {
                    let start = offsets.titles[clusters.start];
                    let end = offsets.titles[clusters.end];
                    if with_depth {
                        push(SceneRole::Annotation, &self.titles[start..end])?;
                    } else {
                        push(
                            SceneRole::Cluster,
                            &self.clusters[clusters.start + start..clusters.end + end],
                        )?;
                    }
                    push(SceneRole::Edge, &self.edges[edges.clone()])?;
                    let start = offsets.captions[edges.start];
                    let end = offsets.captions[edges.end];
                    push(SceneRole::EdgeLabel, &self.captions[start..end])?;
                }
                PaintSpan::Nodes(nodes) => {
                    let start = offsets.nodes[nodes.start].foreground;
                    let end = offsets.nodes[nodes.end].foreground;
                    push(SceneRole::Node, &self.nodes[start..end])?;
                }
            }
        }
        Ok(groups)
    }
}
