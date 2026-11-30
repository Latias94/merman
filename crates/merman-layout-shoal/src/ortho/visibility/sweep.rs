//! Sweep each axis to find the visible runs of obstacle corners and the
//! midlines between opposing faces. Only the seed ordinates are compressed.

use super::Bounds;
use crate::model::Axis;
use crate::ortho::{OrthoSegment, axis_id, reset, sort, zero};
use crate::work::{LayoutResult, Work, WorkError, filled, push, reserved};
use std::collections::{HashMap, HashSet, hash_map::Entry};
use std::hash::Hash;

const MAX_DIRECT_TRACE_RECTS: usize = 16;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ortho) enum CorridorSeeds {
    All,
    Centerlines,
    Faces,
}

#[derive(Clone, Copy)]
struct Seed {
    along: f64,
    fixed: f64,
    corner: bool,
    outward: usize,
}

pub(super) fn corridors(
    guides: &[Bounds],
    rects: &[Bounds],
    mode: CorridorSeeds,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<OrthoSegment>> {
    let mut lines = Vec::new();
    let mut known = HashSet::new();
    let mut midlines = [Vec::new(), Vec::new()];
    let include_midlines = mode != CorridorSeeds::Faces;
    let include_faces = mode != CorridorSeeds::Centerlines;
    let count = guides
        .len()
        .checked_mul(4 * usize::from(include_faces) + 2 * usize::from(include_midlines))
        .ok_or(WorkError::ArithmeticOverflow)?;
    let mut seeds = reserved(count)?;
    for axis in [Axis::Horizontal, Axis::Vertical] {
        seeds.clear();
        for &r in guides {
            work.visit(1)?;
            let (along, fixed) = r.project(axis);
            for (outward, along) in along.into_iter().enumerate() {
                if include_faces {
                    for fixed in fixed {
                        seeds.push(Seed {
                            along,
                            fixed,
                            corner: true,
                            outward: if include_midlines { outward } else { 0 },
                        });
                    }
                }
                if include_midlines {
                    seeds.push(Seed {
                        along,
                        fixed: zero(fixed[0].midpoint(fixed[1])),
                        corner: false,
                        outward,
                    });
                }
            }
        }
        let rays = trace(axis, rects, &mut seeds, work)?;
        for (&seed, ray) in seeds.iter().zip(rays) {
            work.visit(1)?;
            let Some([min, max]) = ray else {
                continue;
            };
            if seed.corner && min < max {
                append_run(
                    &mut lines,
                    &mut known,
                    OrthoSegment {
                        axis,
                        fixed: seed.fixed,
                        min,
                        max,
                    },
                    work,
                )?;
            }
            let wall = [min, max][seed.outward];
            if include_midlines && wall.is_finite() && wall != seed.along {
                let fixed = zero(seed.along.midpoint(wall));
                if fixed != seed.along && fixed != wall {
                    push(
                        &mut midlines[1 - axis_id(axis)],
                        Seed {
                            along: seed.fixed,
                            fixed,
                            corner: false,
                            outward: 0,
                        },
                    )?;
                }
            }
        }
    }
    for (axis, seeds) in [Axis::Horizontal, Axis::Vertical]
        .into_iter()
        .zip(&mut midlines)
    {
        let rays = trace(axis, rects, seeds, work)?;
        for (&seed, ray) in seeds.iter().zip(rays) {
            work.visit(1)?;
            if let Some([min, max]) = ray
                && min < max
            {
                append_run(
                    &mut lines,
                    &mut known,
                    OrthoSegment {
                        axis,
                        fixed: seed.fixed,
                        min,
                        max,
                    },
                    work,
                )?;
            }
        }
    }
    Ok(lines)
}

fn append_run(
    lines: &mut Vec<OrthoSegment>,
    known: &mut HashSet<(usize, u64, u64, u64)>,
    run: OrthoSegment,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    work.visit(1)?;
    let key = (
        axis_id(run.axis),
        run.fixed.to_bits(),
        run.min.to_bits(),
        run.max.to_bits(),
    );
    if insert_distinct(known, key)? {
        push(lines, run)?;
    }
    Ok(())
}

fn insert_distinct<T: Eq + Hash>(set: &mut HashSet<T>, key: T) -> LayoutResult<bool> {
    // Check for an existing key before growing a full table. When a bucket is
    // already available, insert performs the only lookup and cannot grow.
    if set.len() == set.capacity() {
        if set.contains(&key) {
            return Ok(false);
        }
        set.try_reserve(1)
            .map_err(|_| crate::LayoutError::AllocationLimit)?;
    }
    Ok(set.insert(key))
}

struct Block {
    along: [f64; 2],
    first: usize,
    end: usize,
}

#[derive(Clone, Copy)]
struct Event {
    at: f64,
    first: usize,
    end: usize,
    opens: bool,
}

#[derive(Clone, Copy)]
struct Cell {
    covered: usize,
    last_wall: f64,
}

const EMPTY: Cell = Cell {
    covered: 0,
    last_wall: f64::NEG_INFINITY,
};

/// Forward and reverse sweeps get the nearest wall on either side of each seed.
/// A range update touches only O(log n) tree cells, independent of its height.
fn trace(
    axis: Axis,
    rects: &[Bounds],
    seeds: &mut Vec<Seed>,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    if seeds.is_empty() {
        return Ok(Vec::new());
    }
    // Only the dense sweep needs seeds ordered along the travel axis. Keep the
    // first occurrence of each exact seed for the direct and sparse cases.
    let mut seen = HashSet::new();
    let mut write = 0;
    for read in 0..seeds.len() {
        work.visit(1)?;
        let seed = seeds[read];
        let key = (
            seed.along.to_bits(),
            seed.fixed.to_bits(),
            seed.corner,
            seed.outward,
        );
        if insert_distinct(&mut seen, key)? {
            seeds[write] = seed;
            write += 1;
        }
    }
    seeds.truncate(write);
    if rects.len() <= MAX_DIRECT_TRACE_RECTS {
        return trace_direct(axis, rects, seeds, work);
    }
    trace_swept(axis, rects, seeds, work)
}

fn trace_direct(
    axis: Axis,
    rects: &[Bounds],
    seeds: &[Seed],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    work.charge(seeds.len())?;
    let mut rays = reserved(seeds.len())?;
    'seed: for seed in seeds {
        work.visit(rects.len() + 1)?;
        let mut span = [f64::NEG_INFINITY, f64::INFINITY];
        for &rect in rects {
            let ([start, end], [low, high]) = rect.project(axis);
            if low < seed.fixed && seed.fixed < high {
                if end <= seed.along {
                    span[0] = span[0].max(end);
                } else if start >= seed.along {
                    span[1] = span[1].min(start);
                } else {
                    rays.push(None);
                    continue 'seed;
                }
            }
        }
        rays.push(Some(span));
    }
    Ok(rays)
}

fn trace_swept(
    axis: Axis,
    rects: &[Bounds],
    seeds: &mut [Seed],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    let mut ordinates = HashMap::new();
    let mut fixed = Vec::new();
    for seed in seeds.iter() {
        work.visit(1)?;
        let bits = seed.fixed.to_bits();
        if ordinates.len() == ordinates.capacity() {
            if ordinates.contains_key(&bits) {
                continue;
            }
            ordinates
                .try_reserve(1)
                .map_err(|_| crate::LayoutError::AllocationLimit)?;
        }
        if let Entry::Vacant(entry) = ordinates.entry(bits) {
            entry.insert(0);
            push(&mut fixed, seed.fixed)?;
        }
    }
    sort(&mut fixed, f64::total_cmp, work)?;
    // Reuse the compressed row for every seed on the same ordinate.
    for (row, fixed) in fixed.iter().enumerate() {
        work.visit(1)?;
        *ordinates.get_mut(&fixed.to_bits()).expect("known row") = row;
    }

    let mut blocks = reserved(rects.len())?;
    let lookup = fixed.len().ilog2() as usize + 1;
    let mut incidences = 0usize;
    for &r in rects {
        work.visit(2 * lookup)?;
        let (along, across) = r.project(axis);
        let first = fixed.partition_point(|&x| x <= across[0]);
        let end = fixed.partition_point(|&x| x < across[1]);
        if first < end {
            incidences = incidences.saturating_add(end - first);
            blocks.push(Block { along, first, end });
        }
    }
    if blocks.is_empty() {
        work.charge(seeds.len())?;
        return filled(seeds.len(), Some([f64::NEG_INFINITY, f64::INFINITY]));
    }
    if incidences <= seeds.len().saturating_add(blocks.len()).saturating_mul(2) {
        return trace_projected(&mut blocks, &ordinates, seeds, work);
    }
    sort(seeds, |a, b| a.along.total_cmp(&b.along), work)?;
    let size = fixed
        .len()
        .checked_next_power_of_two()
        .ok_or(WorkError::ArithmeticOverflow)?;
    let cells = size.checked_mul(2).ok_or(WorkError::ArithmeticOverflow)?;
    let mut events = reserved(
        blocks
            .len()
            .checked_mul(2)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
    let mut tree = Vec::new();
    work.charge(seeds.len())?;
    let mut rays = filled(seeds.len(), Some([f64::NEG_INFINITY, f64::INFINITY]))?;
    for block in &blocks {
        work.visit(1)?;
        let [a, b] = block.along;
        for (at, opens) in [(a, true), (b, false)] {
            events.push(Event {
                at,
                first: block.first,
                end: block.end,
                opens,
            });
        }
    }
    sort(
        &mut events,
        |a, b| a.at.total_cmp(&b.at).then_with(|| a.opens.cmp(&b.opens)),
        work,
    )?;
    let mut rows = reserved(seeds.len())?;
    for seed in seeds.iter() {
        work.visit(1)?;
        rows.push(size + ordinates[&seed.fixed.to_bits()]);
    }
    for reverse in [false, true] {
        reset(&mut tree, cells, EMPTY, work)?;
        let mut next = 0;
        for i in 0..seeds.len() {
            let i = if reverse { seeds.len() - 1 - i } else { i };
            let seed = seeds[i];
            let at = if reverse { -seed.along } else { seed.along };
            // Ends before a seed and starts after it keep exact wall faces legal.
            while next < events.len() {
                let e = if reverse {
                    let e = events[events.len() - 1 - next];
                    Event {
                        at: zero(-e.at),
                        opens: !e.opens,
                        ..e
                    }
                } else {
                    events[next]
                };
                if e.at > at || (e.at == at && e.opens) {
                    break;
                }
                update(&mut tree, e, size, work)?;
                next += 1;
            }
            let mut index = rows[i];
            let mut wall = f64::NEG_INFINITY;
            let mut blocked = false;
            while index != 0 {
                work.visit(1)?;
                let cell = tree[index];
                blocked |= cell.covered != 0;
                wall = wall.max(cell.last_wall);
                index /= 2;
            }
            if blocked {
                rays[i] = None;
            } else if let Some(span) = &mut rays[i] {
                span[usize::from(reverse)] = if reverse { zero(-wall) } else { wall };
            }
        }
    }
    Ok(rays)
}

/// Sparse projections enumerate row/obstacle incidences once. An unordered
/// seed then looks up only the wall intervals in its own row.
fn trace_projected(
    blocks: &mut [Block],
    ordinates: &HashMap<u64, usize>,
    seeds: &[Seed],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    sort(blocks, |a, b| a.along[0].total_cmp(&b.along[0]), work)?;
    work.charge(ordinates.len())?;
    let mut rows = filled(ordinates.len(), Vec::<[f64; 2]>::new())?;
    for block in blocks {
        for runs in &mut rows[block.first..block.end] {
            work.visit(1)?;
            if let Some(last) = runs.last_mut()
                && block.along[0] < last[1]
            {
                last[1] = last[1].max(block.along[1]);
            } else {
                push(runs, block.along)?;
            }
        }
    }
    let mut rays = reserved(seeds.len())?;
    for seed in seeds {
        work.visit(1)?;
        let runs = &rows[ordinates[&seed.fixed.to_bits()]];
        work.visit(runs.len().checked_ilog2().unwrap_or_default() as usize + 1)?;
        let cursor = runs.partition_point(|run| run[1] <= seed.along);
        let left = cursor
            .checked_sub(1)
            .map_or(f64::NEG_INFINITY, |i| runs[i][1]);
        let right = runs.get(cursor).map_or(f64::INFINITY, |run| run[0]);
        rays.push((seed.along <= right).then_some([left, right]));
    }
    Ok(rays)
}

fn update(tree: &mut [Cell], event: Event, size: usize, work: &mut Work<'_>) -> LayoutResult<()> {
    let (mut first, mut end) = (size + event.first, size + event.end);
    let touch = |cell: &mut Cell| {
        if event.opens {
            cell.covered += 1;
        } else {
            cell.covered -= 1;
            cell.last_wall = event.at;
        }
    };
    while first < end {
        work.visit(1)?;
        if first % 2 == 1 {
            touch(&mut tree[first]);
            first += 1;
        }
        if end % 2 == 1 {
            end -= 1;
            touch(&mut tree[end]);
        }
        first /= 2;
        end /= 2;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::NoopWorkControl;

    #[test]
    fn small_scopes_match_the_sweep_at_shared_faces_and_inside_overlapping_boxes() {
        let walls = [
            Bounds {
                x: [0.0, 10.0],
                y: [0.0, 10.0],
            },
            Bounds {
                x: [10.0, 20.0],
                y: [-5.0, 15.0],
            },
            Bounds {
                x: [5.0, 15.0],
                y: [8.0, 12.0],
            },
        ];
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        for axis in [Axis::Horizontal, Axis::Vertical] {
            let mut seeds: Vec<_> = [-5., 0., 5., 8., 10., 12., 15., 20.]
                .into_iter()
                .flat_map(|along| {
                    [-5., 0., 5., 8., 10., 12., 15., 20.]
                        .into_iter()
                        .map(move |fixed| Seed {
                            along,
                            fixed,
                            corner: true,
                            outward: 0,
                        })
                })
                .collect();
            assert_eq!(
                trace_direct(axis, &walls, &seeds, &mut work).unwrap(),
                trace_swept(axis, &walls, &mut seeds, &mut work).unwrap(),
            );
        }
    }

    #[test]
    fn dense_axis_projection_matches_direct_rays_at_touching_faces() {
        let walls: Vec<_> = (0..40)
            .map(|col| Bounds {
                x: [f64::from(col) * 2.0, f64::from(col + 1) * 2.0],
                y: [0.0, 40.0],
            })
            .collect();
        let mut seeds: Vec<_> = [0.0, 39.0, 40.0, 80.0]
            .into_iter()
            .flat_map(|along| {
                (0..=40).map(move |row| Seed {
                    along,
                    fixed: f64::from(row),
                    corner: true,
                    outward: 0,
                })
            })
            .collect();
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        assert_eq!(
            trace_swept(Axis::Horizontal, &walls, &mut seeds, &mut work).unwrap(),
            trace_direct(Axis::Horizontal, &walls, &seeds, &mut work).unwrap(),
        );
    }
}
