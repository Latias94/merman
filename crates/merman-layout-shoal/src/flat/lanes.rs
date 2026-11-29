//! Place all visible lane contents on one set of flat ranks.

use super::{Expanded, bus, expand, extras, hub, order, pack, position, refine, routing, validate};
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{Axis, Graph, LayoutError, LayoutOutput, LayoutStats, Options, Size, WorkError};

#[derive(Clone, Copy)]
pub(crate) struct Column {
    pub(crate) min_width: f64,
    pub(crate) padding: [f64; 2],
}

/// Column slots with a physical span, excluding shells that only carry boundary ports.
pub(crate) struct ColumnOrder {
    active: Vec<usize>,
    ordinal: Vec<usize>,
}

impl ColumnOrder {
    pub(crate) fn new(
        columns: &[Column],
        owners: &[usize],
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        work.charge(columns.len())?;
        for &owner in owners {
            work.visit(1)?;
            if columns[owner].min_width == 0.0 {
                return Err(LayoutError::InvalidInput(
                    "a boundary-only swimlane cannot have items",
                ));
            }
        }
        let mut active = reserved(columns.len())?;
        let mut ordinal = reserved(columns.len())?;
        for (index, column) in columns.iter().enumerate() {
            work.visit(1)?;
            ordinal.push(active.len());
            if column.min_width > 0.0 {
                active.push(index);
            }
        }
        Ok(Self { active, ordinal })
    }

    pub(crate) fn neighbor(&self, column: usize, after: bool) -> Option<usize> {
        let index = self.ordinal[column];
        let neighbor = if after {
            index + usize::from(self.active.get(index) == Some(&column))
        } else {
            index.checked_sub(1)?
        };
        self.active.get(neighbor).copied()
    }
}

#[derive(Clone, Copy)]
pub(super) struct Columns<'a> {
    pub(super) owners: &'a [usize],
    pub(super) content: &'a [[f64; 2]],
}

fn expanded_owners(
    g: &Expanded,
    items: &[usize],
    order: &ColumnOrder,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<usize>> {
    work.charge(g.rank.len())?;
    let mut owners = reserved(g.rank.len())?;
    owners.extend_from_slice(items);
    owners.resize(g.rank.len(), 0);
    for chain in &g.chains {
        work.visit(chain.len())?;
        let [first, inside @ .., last] = chain.as_slice() else {
            continue;
        };
        let (a, b) = (
            order.ordinal[owners[*first as usize]],
            order.ordinal[owners[*last as usize]],
        );
        let steps = (inside.len() + 1) as u64;
        for (i, &v) in inside.iter().enumerate() {
            // Ordinals and expanded vertex indices are bounded by u32. Interpolate by
            // logical rank so that an omitted or empty rank does not move a separator.
            let r0 = g.logical_rank[g.rank[*first as usize] as usize];
            let r1 = g.logical_rank[g.rank[*last as usize] as usize];
            let r = g.logical_rank[g.rank[v as usize] as usize];
            let portion = if r0 < r1 {
                (r - r0) as f64 / (r1 - r0) as f64
            } else {
                (i + 1) as f64 / steps as f64
            };
            let column = (a as f64 + (b as f64 - a as f64) * portion).round() as usize;
            owners[v as usize] = order.active[column];
        }
    }
    Ok(owners)
}

struct Placement {
    shells: Vec<[f64; 2]>,
    content: Vec<[f64; 2]>,
    shifts: Vec<f64>,
    span: f64,
}

fn place(columns: &[Column], spans: &[[f64; 2]], work: &mut Work<'_>) -> LayoutResult<Placement> {
    work.charge(columns.len())?;
    let mut result = Placement {
        shells: reserved(columns.len())?,
        content: reserved(columns.len())?,
        shifts: reserved(columns.len())?,
        span: 0.0,
    };
    for (column, &[left, right]) in columns.iter().zip(spans) {
        work.visit(1)?;
        let natural = right - left;
        let [before, after] = column.padding;
        let width = (before + natural + after).max(column.min_width);
        let first = result.span;
        result.span += width;
        if !result.span.is_finite() || (width != 0.0 && result.span <= first) {
            return Err(LayoutError::InvalidInput(
                "swimlane width exceeds coordinate precision",
            ));
        }
        result.shells.push([first, result.span]);
        result.content.push([first + before, result.span - after]);
        let shift = first + before + (width - before - after - natural).max(0.0) / 2.0 - left;
        if !shift.is_finite() {
            return Err(WorkError::ArithmeticOverflow.into());
        }
        result.shifts.push(shift);
    }
    Ok(result)
}

pub(crate) fn run(
    graph: &Graph,
    options: &Options,
    g: &mut Expanded,
    items: &[usize],
    columns: &[Column],
    (order, deferred): (&ColumnOrder, &[bool]),
    work: &mut Work<'_>,
) -> LayoutResult<(LayoutOutput, Vec<[f64; 2]>)> {
    debug_assert_eq!(items.len(), graph.nodes.len());
    let mut options = *options;
    options.inline_labels = false;
    work.charge(columns.len())?;
    let mut spans = filled(columns.len(), [f64::INFINITY, f64::NEG_INFINITY])?;
    let Some(c) = validate::collect(graph, &options, true, work)?.pop() else {
        spans.fill([0.0, 0.0]);
        let placement = place(columns, &spans, work)?;
        let bounds = match graph.direction.axis() {
            Axis::Vertical => Size {
                width: placement.span,
                height: 0.0,
            },
            Axis::Horizontal => Size {
                width: 0.0,
                height: placement.span,
            },
        };
        return Ok((
            LayoutOutput {
                bounds,
                direction: graph.direction,
                ..Default::default()
            },
            placement.shells,
        ));
    };
    let options = &options;
    let ranking = expand::Ranking::new(&c, options, work)?;
    expand::build(&c, &ranking, graph, options, (&[], deferred), work, g)?;
    let orientation = ranking.orientation;
    g.exterior_lanes.clear();
    let owners = expanded_owners(g, items, order, work)?;
    let topological_crossings = order::constrained_lanes(g, &c, &owners, options, work)?;
    let mut x = position::assign_scoped(
        g,
        &c,
        Some(&orientation),
        (graph, options),
        Some((&owners, columns.len())),
        work,
    )?;
    for (v, (&x, &lane)) in x.iter().zip(&owners).enumerate() {
        work.visit(1)?;
        let (before, after) = position::extents(g, &c, options, v as u32);
        let [lo, hi] = &mut spans[lane];
        *lo = lo.min(x - before);
        *hi = hi.max(x + after);
    }
    work.visit(spans.len())?;
    for span in &mut spans {
        if span[0] == f64::INFINITY {
            *span = [0.0, 0.0];
        }
    }
    let mut placement = place(columns, &spans, work)?;
    work.visit(x.len())?;
    for (x, &lane) in x.iter_mut().zip(&owners) {
        *x += placement.shifts[lane];
    }
    let columns = Columns {
        owners: &owners,
        content: &placement.content,
    };
    refine::refine_in_columns(
        g,
        &c,
        &orientation,
        graph,
        options,
        &mut x,
        Some(columns),
        work,
    )?;
    let (mut drawing, inline) = routing::route_with_label_gaps(
        g,
        &c,
        &orientation,
        graph,
        options,
        &mut x,
        Some(columns),
        work,
    )?;
    debug_assert!(inline.is_empty());
    extras::finish(&mut drawing, g, &c, graph, options, work)?;
    hub::spread_with_scratch(&mut drawing, &c, graph, options, &mut g.hub_scratch, work)?;
    // Compound assembly measures crossings once the lane contacts and nested legs are stitched.
    bus::bundle(&mut drawing, &c, graph, options, work)?;
    let stats = LayoutStats {
        components: 1,
        scc_cyclic_count: orientation.cyclic_sccs,
        reversed_edges: orientation.reversed.iter().filter(|&&r| r).count(),
        dummy_nodes: g.rank.len() - c.nodes.len(),
        direct_fallback_edges: g
            .direct
            .iter()
            .zip(&c.links)
            .filter(|&(&direct, link)| direct && !expand::is_deferred(deferred, link.edge))
            .count(),
        topological_crossings,
        ..Default::default()
    };
    let ranks = if options.capture_node_ranks {
        work.charge(c.nodes.len())?;
        let mut ranks = reserved(c.nodes.len())?;
        ranks.extend_from_slice(&g.rank[..c.nodes.len()]);
        ranks
    } else {
        Vec::new()
    };
    let mut tile = pack::Tile::new(c.ids, ranks, drawing, graph, options.width_policy, work)?;
    let shift = tile.cover_columns(placement.span, graph.direction)?;
    work.visit(placement.shells.len())?;
    for column in &mut placement.shells {
        column[0] += shift;
        column[1] += shift;
    }
    work.charge(1)?;
    let mut tiles = reserved(1)?;
    tiles.push(tile);
    let drawing = pack::assemble(tiles, graph, options, stats, work)?;
    Ok((drawing, placement.shells))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EdgeSpec, NodeId, NodeSpec, NoopWorkControl, RankConstraint};

    #[test]
    fn rank_constraints_span_columns_without_allocating_lane_routes() {
        let graph = Graph {
            nodes: (0..3)
                .map(|seq| {
                    NodeSpec::new(
                        Size {
                            width: 24.0,
                            height: 16.0,
                        },
                        seq,
                    )
                })
                .collect(),
            edges: vec![EdgeSpec::new(NodeId(1).into(), NodeId(2).into())],
            rank_constraints: vec![RankConstraint::new(NodeId(0).into(), NodeId(1).into(), 1)],
            ..Graph::default()
        };
        let columns = [Column {
            min_width: 60.0,
            padding: [10.0, 10.0],
        }; 2];
        let items = [1, 0, 0];
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let order = ColumnOrder::new(&columns, &items, &mut work).unwrap();
        let options = Options {
            capture_node_ranks: true,
            ..Options::default()
        };
        let (drawing, _) = run(
            &graph,
            &options,
            &mut Expanded::default(),
            &items,
            &columns,
            (&order, &[]),
            &mut work,
        )
        .unwrap();
        assert_eq!(drawing.node_ranks, [0, 1, 2]);
        assert!(drawing.nodes[1].x < drawing.nodes[0].x);
        assert_eq!(drawing.edges.len(), 1);
        assert_eq!(drawing.stats.dummy_nodes, 0);
        assert_eq!(drawing.stats.direct_fallback_edges, 0);
    }

    #[test]
    fn empty_columns_can_share_a_boundary_without_hiding_precision_loss() {
        let column = |min_width| Column {
            min_width,
            padding: [0.0, 0.0],
        };
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let spans = [[0.0, 0.0]; 2];
        let placement = place(&[column(8.0), column(0.0)], &spans, &mut work).unwrap();
        assert_eq!(placement.shells, [[0.0, 8.0], [8.0, 8.0]]);
        assert_eq!(placement.content, placement.shells);
        assert!(matches!(
            place(&[column(2.0_f64.powi(54)), column(1.0)], &spans, &mut work),
            Err(LayoutError::InvalidInput(_))
        ));
    }
}
