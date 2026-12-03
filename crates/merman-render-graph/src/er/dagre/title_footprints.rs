use super::{ErDagreGraph, GROUP_TITLE_INSET};
use dugong::Point;
use dugong::util::{Rect, intersect_rect};
use merman_render_core::layout_work::OperationLayoutWorkControl;
use merman_render_core::{Error, LayoutPoint, Result};
use std::collections::HashMap;

#[derive(Clone, Copy, Default)]
struct ClearanceShortfall {
    top_band: f64,
    min_width: f64,
}

#[derive(Clone, Copy)]
enum Footprint {
    Leaf { width: f64, height: f64 },
    Compound { ancestor_band: f64 },
}

#[derive(Default)]
pub(super) struct TitleFootprints(Vec<Option<Footprint>>);

impl TitleFootprints {
    pub(super) fn solve(
        graph: &mut ErDagreGraph,
        html_titles: Option<&HashMap<String, (f64, f64)>>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        solve_graph(graph, work)?;
        let Some(titles) = html_titles else {
            return Ok(Self::default());
        };
        let shortfalls = title_clearance_shortfalls(graph, titles, work)?;
        if shortfalls.is_empty() {
            return Ok(Self::default());
        }
        let footprints = Self::reserve(graph, &shortfalls, work)?;
        solve_graph(graph, work)?;
        footprints.restore(graph, work)?;
        Ok(footprints)
    }

    /// Dagre derives compound rectangles from their leaves. Propagate only missing title height
    /// in physical Y and send any minimum width down one child branch.
    fn reserve(
        graph: &mut ErDagreGraph,
        shortfalls: &HashMap<&str, ClearanceShortfall>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        work.charge_adapter(
            work.checked_add(graph.node_slot_count(), graph.node_order_slot_count())?,
        )?;
        let mut footprints = Vec::new();
        footprints
            .try_reserve_exact(graph.node_slot_count())
            .map_err(|_| Error::LayoutAllocationFailed { backend: "er" })?;
        footprints.resize(graph.node_slot_count(), None);
        let mut stack = Vec::new();
        stack
            .try_reserve_exact(graph.node_count())
            .map_err(|_| Error::LayoutAllocationFailed { backend: "er" })?;
        graph.for_each_node_ix(|index, id, _| {
            if graph.parent(id).is_none() {
                stack.push((index, 0.0_f64, 0.0_f64));
            }
        });

        while let Some((index, ancestor_band, min_width)) = stack.pop() {
            work.charge_adapter(1)?;
            let id = graph.node_id_by_ix(index).expect("live ER layout node");
            if graph.child_count(id) > 0 {
                if ancestor_band > 0.0 {
                    footprints[index] = Some(Footprint::Compound { ancestor_band });
                }
                let shortfall = shortfalls.get(id).copied().unwrap_or_default();
                let child_band = ancestor_band + shortfall.top_band;
                let child_min_width = min_width.max(shortfall.min_width);
                work.charge_adapter(graph.child_order_slot_count(id))?;
                for (ordinal, child) in graph.children_iter(id).enumerate() {
                    let child = graph.node_ix(child).expect("live ER layout child");
                    let min_width = if ordinal == 0 { child_min_width } else { 0.0 };
                    stack.push((child, child_band, min_width));
                }
                let compound = graph
                    .node_label_mut_by_ix(index)
                    .expect("live ER layout compound");
                compound.width = 0.0;
                compound.height = 0.0;
            } else {
                let node = graph
                    .node_label_mut_by_ix(index)
                    .expect("live ER layout leaf");
                if ancestor_band > 0.0 || min_width > node.width {
                    footprints[index] = Some(Footprint::Leaf {
                        width: node.width,
                        height: node.height,
                    });
                    node.width = node.width.max(min_width);
                    node.height += 2.0 * ancestor_band;
                }
            }
        }
        Ok(Self(footprints))
    }

    fn restore(
        &self,
        graph: &mut ErDagreGraph,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<()> {
        work.charge_adapter(work.checked_add(self.0.len(), graph.edge_count())?)?;
        for (index, footprint) in self.0.iter().enumerate() {
            let Some(footprint) = footprint else {
                continue;
            };
            let node = graph
                .node_label_mut_by_ix(index)
                .expect("live ER layout footprint");
            match *footprint {
                Footprint::Leaf { width, height } => {
                    node.width = width;
                    node.height = height;
                }
                Footprint::Compound { ancestor_band } => {
                    node.height = (node.height - 2.0 * ancestor_band).max(1.0);
                }
            }
        }
        Ok(())
    }

    pub(super) fn reclip_terminals(
        &self,
        graph: &ErDagreGraph,
        source: &str,
        target: &str,
        points: &mut [LayoutPoint],
    ) {
        if self.0.is_empty() || points.len() < 2 {
            return;
        }
        let last = points.len() - 1;
        for (id, ordinal) in [(source, 0), (target, last)] {
            let index = graph.node_ix(id).expect("live ER relationship endpoint");
            if self.0[index].is_none() {
                continue;
            }
            let node = graph
                .node_label_by_ix(index)
                .expect("live ER layout footprint");
            let point = &mut points[ordinal];
            let contact = intersect_rect(
                Rect {
                    x: node.x.unwrap_or_default(),
                    y: node.y.unwrap_or_default(),
                    width: node.width,
                    height: node.height,
                },
                Point {
                    x: point.x,
                    y: point.y,
                },
            );
            *point = LayoutPoint {
                x: contact.x,
                y: contact.y,
            };
        }
    }
}

fn solve_graph(graph: &mut ErDagreGraph, work: &mut OperationLayoutWorkControl) -> Result<()> {
    #[cfg(feature = "benchmark-stages")]
    let _stage =
        merman_model::benchmark_stages::enter(merman_model::benchmark_stages::Stage::LayoutSolve);
    dugong::layout_controlled(graph, work).map_err(|error| work.map_dugong_error(error))
}

fn title_clearance_shortfalls<'a>(
    graph: &ErDagreGraph,
    titles: &'a HashMap<String, (f64, f64)>,
    work: &mut OperationLayoutWorkControl,
) -> Result<HashMap<&'a str, ClearanceShortfall>> {
    const EPSILON: f64 = 1e-6;
    work.charge_adapter(titles.capacity())?;
    let mut shortfalls = HashMap::new();
    for (id, &(width, height)) in titles {
        if graph.child_count(id) == 0 || (width == 0.0 && height == 0.0) {
            continue;
        }
        let group = graph.node(id).expect("live ER layout compound");
        let group_top = group.y.unwrap_or_default() - group.height / 2.0;
        work.charge_adapter(graph.child_order_slot_count(id))?;
        let member_top = graph
            .children_iter(id)
            .filter_map(|child| graph.node(child))
            .map(|child| child.y.unwrap_or_default() - child.height / 2.0)
            .fold(f64::INFINITY, f64::min);
        let top_band = height + GROUP_TITLE_INSET - (member_top - group_top);
        let min_width = width + 2.0 * GROUP_TITLE_INSET;
        let shortfall = ClearanceShortfall {
            top_band: if top_band > EPSILON { top_band } else { 0.0 },
            min_width: if min_width - group.width > EPSILON {
                min_width
            } else {
                0.0
            },
        };
        if shortfall.top_band > 0.0 || shortfall.min_width > 0.0 {
            shortfalls
                .try_reserve(1)
                .map_err(|_| Error::LayoutAllocationFailed { backend: "er" })?;
            shortfalls.insert(id.as_str(), shortfall);
        }
    }
    Ok(shortfalls)
}
