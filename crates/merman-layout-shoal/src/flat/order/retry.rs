use super::super::Expanded;
use crate::work::{LayoutResult, Work, filled, reserved};
use crate::{LayoutError, WorkError};
use std::collections::HashMap;

type Tier = (u64, bool);

/// A physical caption tier can be added without moving an occupied logical rank. A vertex
/// on an existing tier is identified by its real node or by the edge strand through that tier.
fn tiers(g: &Expanded) -> impl Iterator<Item = Tier> {
    let mut inserted = g.inserted_ranks.iter().copied().peekable();
    let mut shift = 0;
    g.logical_rank
        .iter()
        .enumerate()
        .map(move |(rank, &logical)| {
            let split = inserted.next_if_eq(&(rank as u32)).is_some();
            shift += u64::from(split);
            (logical - shift, split)
        })
}

fn strands(g: &Expanded, nodes: usize, work: &mut Work<'_>) -> LayoutResult<Vec<usize>> {
    work.charge(g.rank.len())?;
    let mut strands = reserved(g.rank.len())?;
    strands.extend(0..g.rank.len());
    for (edge, chain) in g.chains.iter().enumerate() {
        work.visit(chain.len())?;
        let strand = nodes
            .checked_add(edge)
            .ok_or(WorkError::ArithmeticOverflow)?;
        for &v in &chain[1..chain.len() - 1] {
            strands[v as usize] = strand;
        }
    }
    Ok(strands)
}

pub(in crate::flat) struct CaptionOrder {
    rows: Vec<(Tier, usize)>,
    slots: HashMap<(Tier, usize), usize>,
    crossings: u64,
}

impl CaptionOrder {
    pub(in crate::flat) fn capture(
        g: &Expanded,
        nodes: usize,
        crossings: u64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<Self>> {
        work.visit(g.direct.len())?;
        if g.direct.contains(&true) {
            return Ok(None);
        }
        let strands = strands(g, nodes, work)?;
        work.charge(g.layers.len() + g.rank.len())?;
        let mut rows = reserved(g.layers.len())?;
        let mut slots = HashMap::new();
        slots
            .try_reserve(g.rank.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        for (tier, row) in tiers(g).zip(&g.layers) {
            work.visit(row.len() + 1)?;
            rows.push((tier, row.len()));
            for (slot, &v) in row.iter().enumerate() {
                slots.insert((tier, strands[v as usize]), slot);
            }
        }
        Ok(Some(Self {
            rows,
            slots,
            crossings,
        }))
    }

    pub(in crate::flat) fn restore(
        self,
        g: &mut Expanded,
        nodes: usize,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<u64>> {
        work.visit(g.direct.len())?;
        if g.direct.contains(&true) {
            return Ok(None);
        }
        let strands = strands(g, nodes, work)?;
        work.charge(2 * g.rank.len() + g.layers.len())?;
        let mut positions = filled(g.rank.len(), 0usize)?;
        let mut restored = reserved(g.layers.len())?;
        let mut prior = self.rows.into_iter().peekable();
        for (tier, row) in tiers(g).zip(&g.layers) {
            work.visit(row.len() + 1)?;
            if prior.peek().is_some_and(|(key, _)| *key < tier) {
                return Ok(None);
            }
            if let Some((_, count)) = prior.next_if(|(key, _)| *key == tier) {
                if count != row.len() {
                    return Ok(None);
                }
                let mut ordered = filled(count, u32::MAX)?;
                for &v in row {
                    let Some(&slot) = self.slots.get(&(tier, strands[v as usize])) else {
                        return Ok(None);
                    };
                    if std::mem::replace(&mut ordered[slot], v) != u32::MAX {
                        return Ok(None);
                    }
                    positions[v as usize] = slot;
                }
                restored.push(ordered);
            } else {
                restored.push(Vec::new());
            }
        }
        if prior.next().is_some() {
            return Ok(None);
        }
        for (rank, row) in g.layers.iter().enumerate() {
            work.visit(1)?;
            if !restored[rank].is_empty() {
                continue;
            }
            work.visit(row.len())?;
            if rank == 0
                || restored[rank - 1].is_empty()
                || restored.get(rank + 1).is_none_or(Vec::is_empty)
                || row.iter().any(|&v| {
                    (v as usize) < nodes || g.pred.at(v).len() != 1 || g.succ.at(v).len() != 1
                })
            {
                return Ok(None);
            }
            // Follow the upstream port slots. Strands sharing one port already have no
            // crossing above the split, so put those in downstream port order.
            let mut ordered = reserved(row.len())?;
            ordered.extend_from_slice(row);
            work.charge_sort(row.len())?;
            ordered.sort_unstable_by(|&a, &b| {
                let [a_in, b_in] = [a, b].map(|v| g.pred.at(v)[0] as usize);
                positions[g.from[a_in] as usize]
                    .cmp(&positions[g.from[b_in] as usize])
                    .then(super::numeric_cmp(
                        g.source_offset[a_in],
                        g.source_offset[b_in],
                    ))
                    .then_with(|| {
                        let [a_out, b_out] = [a, b].map(|v| g.succ.at(v)[0] as usize);
                        positions[g.to[a_out] as usize]
                            .cmp(&positions[g.to[b_out] as usize])
                            .then(super::numeric_cmp(
                                g.target_offset[a_out],
                                g.target_offset[b_out],
                            ))
                    })
                    .then(a.cmp(&b))
            });
            restored[rank] = ordered;
        }
        std::mem::swap(&mut g.layers, &mut restored);
        let crossings = super::count_ordered(g, work)?;
        if crossings > self.crossings {
            std::mem::swap(&mut g.layers, &mut restored);
            return Ok(None);
        }
        Ok(Some(crossings))
    }
}
