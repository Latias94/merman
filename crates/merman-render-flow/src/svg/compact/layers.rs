use merman_model::OperationPhase;
use merman_render_core::{
    Result,
    paint_scene::{SceneGroup, SceneInteraction, SceneItem, SceneRole},
    resources::OperationWorkMeter,
};
use rustc_hash::FxHashMap;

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
        interaction: None,
        items,
    }
}

pub(super) type Interactions<'a> = FxHashMap<&'a str, SceneInteraction<'a>>;

fn push_group<'a>(groups: &mut Vec<SceneGroup<'a>>, group: SceneGroup<'a>) -> Result<()> {
    if !group.items.is_empty() {
        reserve(groups, 1)?;
        groups.push(group);
    }
    Ok(())
}

fn split_interactions<'a>(
    group: SceneGroup<'a>,
    spans: impl Iterator<Item = (&'a str, std::ops::Range<usize>)>,
    interactions: &'a Interactions<'a>,
    groups: &mut Vec<SceneGroup<'a>>,
    meter: &OperationWorkMeter,
) -> Result<()> {
    let mut start = 0;
    if !interactions.is_empty() {
        for (id, span) in spans {
            meter.charge_emit_work(1)?;
            if let Some(interaction) = interactions.get(id) {
                push_group(
                    groups,
                    SceneGroup {
                        items: &group.items[start..span.start],
                        ..group
                    },
                )?;
                push_group(
                    groups,
                    SceneGroup {
                        items: &group.items[span.clone()],
                        interaction: Some(interaction),
                        ..group
                    },
                )?;
                start = span.end;
            }
        }
    }
    push_group(
        groups,
        SceneGroup {
            items: &group.items[start..],
            ..group
        },
    )
}

pub(super) fn with_flat_node_interactions<'a>(
    flat: &[SceneGroup<'a>],
    ids: &[&'a str],
    offsets: &GroupOffsets,
    interactions: &'a Interactions<'a>,
    meter: &OperationWorkMeter,
) -> Result<Vec<SceneGroup<'a>>> {
    let mut groups = Vec::new();
    for &group in flat {
        if matches!(group.role, SceneRole::Node) {
            let spans = ids.iter().copied().zip(
                offsets
                    .nodes
                    .windows(2)
                    .map(|pair| pair[0].foreground..pair[1].foreground),
            );
            split_interactions(group, spans, interactions, &mut groups, meter)?;
        } else {
            push_group(&mut groups, group)?;
        }
    }
    Ok(groups)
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
        order: &ProjectionOrder<'a>,
        offsets: &GroupOffsets,
        with_depth: bool,
        interactions: &'a Interactions<'a>,
        meter: &OperationWorkMeter,
    ) -> Result<Vec<SceneGroup<'a>>> {
        let mut groups = Vec::new();
        if with_depth {
            for span in &order.spans {
                meter.charge_emit_work(1)?;
                match span {
                    PaintSpan::Root { clusters, .. } => {
                        let spans = order.clusters[clusters.clone()]
                            .iter()
                            .enumerate()
                            .map(|(index, (cluster, _))| (cluster.id.as_str(), index..index + 1));
                        split_interactions(
                            scene_group(SceneRole::Cluster, &self.clusters[clusters.clone()]),
                            spans,
                            interactions,
                            &mut groups,
                            meter,
                        )?;
                    }
                    PaintSpan::Nodes(nodes) => {
                        let start = offsets.nodes[nodes.start].depth;
                        let end = offsets.nodes[nodes.end].depth;
                        push_group(
                            &mut groups,
                            scene_group(SceneRole::Depth, &self.depth[start..end]),
                        )?;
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
                        push_group(
                            &mut groups,
                            scene_group(SceneRole::Annotation, &self.titles[start..end]),
                        )?;
                    } else {
                        let base = clusters.start + start;
                        let spans = clusters.clone().map(|index| {
                            (
                                order.clusters[index].0.id.as_str(),
                                index + offsets.titles[index] - base
                                    ..index + 1 + offsets.titles[index + 1] - base,
                            )
                        });
                        split_interactions(
                            scene_group(
                                SceneRole::Cluster,
                                &self.clusters[base..clusters.end + end],
                            ),
                            spans,
                            interactions,
                            &mut groups,
                            meter,
                        )?;
                    }
                    push_group(
                        &mut groups,
                        scene_group(SceneRole::Edge, &self.edges[edges.clone()]),
                    )?;
                    let start = offsets.captions[edges.start];
                    let end = offsets.captions[edges.end];
                    push_group(
                        &mut groups,
                        scene_group(SceneRole::EdgeLabel, &self.captions[start..end]),
                    )?;
                }
                PaintSpan::Nodes(nodes) => {
                    let start = offsets.nodes[nodes.start].foreground;
                    let end = offsets.nodes[nodes.end].foreground;
                    let spans = nodes.clone().map(|index| {
                        (
                            order.nodes[index].0,
                            offsets.nodes[index].foreground - start
                                ..offsets.nodes[index + 1].foreground - start,
                        )
                    });
                    split_interactions(
                        scene_group(SceneRole::Node, &self.nodes[start..end]),
                        spans,
                        interactions,
                        &mut groups,
                        meter,
                    )?;
                }
            }
        }
        Ok(groups)
    }
}
