use std::{ops::Range, slice};

use merman_model::OperationPhase;
use merman_render_core::{LayoutCluster, Result, resources::OperationWorkMeter};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::graph::{FlowchartHierarchyPlan, FlowchartRootOffsets};

use super::{FlowchartRenderCtx, FlowchartSvgRoute, invalid, reserve, unsupported};

#[derive(Clone, Copy, Default)]
pub(super) struct RootPlacement {
    /// Adds the absolute wrapper translation to root-local shaft and caption coordinates.
    pub(super) translation: [f64; 2],
    /// Adds the accumulated vertical drift to shapes already in layout coordinates.
    pub(super) delta_y: f64,
}

impl RootPlacement {
    fn child(self, offsets: FlowchartRootOffsets) -> Result<Self> {
        let translation = [offsets.origin_x, self.delta_y + offsets.abs_top_transform];
        let delta_y = self.delta_y + (offsets.abs_top_transform - offsets.origin_y);
        if !translation.into_iter().chain([delta_y]).all(f64::is_finite) {
            return Err(invalid("non-finite Flowchart compact root placement"));
        }
        Ok(Self {
            translation,
            delta_y,
        })
    }
}

struct Frame<'plan, 'data> {
    nodes: slice::Iter<'plan, &'data str>,
    placement: RootPlacement,
}

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) enum PaintSpan {
    Root {
        clusters: Range<usize>,
        edges: Range<usize>,
    },
    Nodes(Range<usize>),
}

#[derive(Default)]
pub(super) struct ProjectionOrder<'a> {
    pub(super) nodes: Vec<(&'a str, f64)>,
    pub(super) clusters: Vec<(&'a LayoutCluster, f64)>,
    pub(super) spans: Vec<PaintSpan>,
    roots: FxHashMap<&'a str, RootPlacement>,
}

impl<'a> ProjectionOrder<'a> {
    pub(super) fn prepare(
        ctx: &FlowchartRenderCtx<'a>,
        hierarchy: &FlowchartHierarchyPlan<'a>,
    ) -> Result<Self> {
        let meter = ctx.work_meter;
        meter.checkpoint(OperationPhase::Emit)?;
        let flat_dom = ctx.layout.route_contract.dom().is_flat();
        let zero_offsets = flat_dom || ctx.layout.route_contract.is_canonical_axis();
        if zero_offsets && !ctx.recursive_clusters.is_empty() {
            return Err(unsupported(meter, "flowchart-nested-or-hidden-geometry"));
        }

        let mut order = Self::default();
        let mut stack = Vec::new();
        let mut edge_count = 0usize;
        let mut covered_nodes = FxHashSet::default();
        order.enter_root(
            hierarchy,
            None,
            RootPlacement::default(),
            meter,
            &mut stack,
            &mut edge_count,
        )?;
        while let Some(frame) = stack.last_mut() {
            let Some(&id) = frame.nodes.next() else {
                stack.pop();
                continue;
            };
            meter.checkpoint(OperationPhase::Emit)?;
            let placement = frame.placement;
            let is_subgraph = ctx.subgraphs_by_id.contains_key(id);
            let cluster_placeholder = is_subgraph
                && (flat_dom || ctx.subgraph_has_children(id))
                && !ctx.is_subgraph_collapsed(id);
            if cluster_placeholder {
                if !zero_offsets && ctx.recursive_clusters.contains(id) {
                    let offsets = hierarchy
                        .root_offsets(id)
                        .ok_or_else(|| invalid("missing Flowchart compact root offsets"))?;
                    let child = placement.child(offsets)?;
                    order.enter_root(
                        hierarchy,
                        Some(id),
                        child,
                        meter,
                        &mut stack,
                        &mut edge_count,
                    )?;
                }
                continue;
            }
            if is_subgraph && matches!(ctx.layout.route_contract, FlowchartSvgRoute::DagreParity) {
                let reason = if ctx.is_subgraph_collapsed(id) {
                    "flowchart-collapsed-cluster"
                } else {
                    "flowchart-empty-cluster"
                };
                return Err(unsupported(meter, reason));
            }
            if !ctx.layout_nodes_by_id.contains_key(id) {
                return Err(unsupported(meter, "flowchart-nested-or-hidden-geometry"));
            }
            covered_nodes
                .try_reserve(1)
                .map_err(|_| invalid("Flowchart compact node coverage capacity"))?;
            if !covered_nodes.insert(id) {
                return Err(invalid("duplicate Flowchart compact layout node"));
            }
            order.push_node(id, placement.delta_y)?;
        }

        meter.charge_emit_work(ctx.layout.nodes.len())?;
        let mut expected_nodes = 0;
        for (index, node) in ctx.layout.nodes.iter().enumerate() {
            if index.is_multiple_of(64) {
                meter.checkpoint(OperationPhase::Emit)?;
            }
            if !node.is_cluster || !ctx.layout_clusters_by_id.contains_key(node.id.as_str()) {
                expected_nodes += 1;
            }
        }
        if covered_nodes.len() != expected_nodes
            || order.clusters.len() != ctx.layout.clusters.len()
            || order.roots.len() != ctx.recursive_clusters.len()
            || edge_count != ctx.edge_order.len()
        {
            return Err(unsupported(meter, "flowchart-nested-or-hidden-geometry"));
        }
        meter.checkpoint(OperationPhase::Emit)?;
        Ok(order)
    }

    fn enter_root<'plan>(
        &mut self,
        hierarchy: &'plan FlowchartHierarchyPlan<'a>,
        id: Option<&'a str>,
        placement: RootPlacement,
        meter: &OperationWorkMeter,
        stack: &mut Vec<Frame<'plan, 'a>>,
        edge_count: &mut usize,
    ) -> Result<()> {
        if id.is_some_and(|id| self.roots.contains_key(id)) {
            return Err(invalid("duplicate Flowchart compact root"));
        }
        let root = hierarchy.root(id)?;
        let work = root
            .dom_order()
            .len()
            .checked_add(root.clusters().len())
            .and_then(|count| count.checked_add(1))
            .ok_or_else(|| meter.arithmetic_overflow())?;
        meter.charge_emit_work(work)?;
        if let Some(id) = id {
            self.roots
                .try_reserve(1)
                .map_err(|_| invalid("Flowchart compact root placement capacity"))?;
            self.roots.insert(id, placement);
        }
        let edge_start = *edge_count;
        *edge_count = edge_count
            .checked_add(root.edges().len())
            .ok_or_else(|| meter.arithmetic_overflow())?;
        let cluster_start = self.clusters.len();
        reserve(&mut self.clusters, root.clusters().len())?;
        for (index, &cluster) in root.clusters().iter().enumerate() {
            if index.is_multiple_of(64) {
                meter.checkpoint(OperationPhase::Emit)?;
            }
            self.clusters.push((cluster, placement.delta_y));
        }
        reserve(&mut self.spans, 1)?;
        self.spans.push(PaintSpan::Root {
            clusters: cluster_start..self.clusters.len(),
            edges: edge_start..*edge_count,
        });
        reserve(stack, 1)?;
        stack.push(Frame {
            nodes: root.dom_order().iter(),
            placement,
        });
        Ok(())
    }

    fn push_node(&mut self, id: &'a str, delta_y: f64) -> Result<()> {
        let start = self.nodes.len();
        reserve(&mut self.nodes, 1)?;
        self.nodes.push((id, delta_y));
        if let Some(PaintSpan::Nodes(range)) = self.spans.last_mut() {
            range.end = self.nodes.len();
        } else {
            reserve(&mut self.spans, 1)?;
            self.spans.push(PaintSpan::Nodes(start..self.nodes.len()));
        }
        Ok(())
    }

    pub(super) fn placement(&self, root: Option<&str>) -> Result<RootPlacement> {
        match root {
            None => Ok(RootPlacement::default()),
            Some(id) => self
                .roots
                .get(id)
                .copied()
                .ok_or_else(|| invalid("missing Flowchart compact root placement")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_root_placement_sums_vertical_drift_and_keeps_absolute_x() {
        let outer = RootPlacement::default()
            .child(FlowchartRootOffsets {
                origin_x: 28.0,
                origin_y: 52.0,
                abs_top_transform: 45.0,
            })
            .unwrap();
        let inner = outer
            .child(FlowchartRootOffsets {
                origin_x: 91.0,
                origin_y: 103.0,
                abs_top_transform: 114.0,
            })
            .unwrap();

        assert_eq!(outer.translation, [28.0, 45.0]);
        assert_eq!(outer.delta_y, -7.0);
        assert_eq!(inner.translation, [91.0, 107.0]);
        assert_eq!(inner.delta_y, 4.0);
        assert!(
            inner
                .child(FlowchartRootOffsets {
                    origin_x: 0.0,
                    origin_y: f64::NAN,
                    abs_top_transform: 20.0,
                })
                .is_err()
        );
    }

    #[test]
    fn adjacent_nodes_share_a_span_without_crossing_a_root_paint_barrier() {
        let mut order = ProjectionOrder::default();
        order.spans.push(PaintSpan::Root {
            clusters: 0..1,
            edges: 0..0,
        });
        order.push_node("A", 0.0).unwrap();
        order.spans.push(PaintSpan::Root {
            clusters: 1..2,
            edges: 0..1,
        });
        order.push_node("B", -7.0).unwrap();
        order.push_node("C", 0.0).unwrap();

        assert_eq!(order.nodes, [("A", 0.0), ("B", -7.0), ("C", 0.0)]);
        assert_eq!(
            order.spans,
            [
                PaintSpan::Root {
                    clusters: 0..1,
                    edges: 0..0,
                },
                PaintSpan::Nodes(0..1),
                PaintSpan::Root {
                    clusters: 1..2,
                    edges: 0..1,
                },
                PaintSpan::Nodes(1..3),
            ]
        );
    }
}
