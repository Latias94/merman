//! Sweep each axis to find the visible runs of obstacle corners and the
//! midlines between opposing faces. Only the seed ordinates are compressed.

use super::Bounds;
use crate::model::Axis;
use crate::ortho::{OrthoSegment, axis_id, reset, sort, zero};
use crate::work::{LayoutResult, Work, WorkError, filled, push, reserved};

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
    let mut midlines = [Vec::new(), Vec::new()];
    let (include_midlines, include_faces) = (
        mode != CorridorSeeds::Faces,
        mode != CorridorSeeds::Centerlines,
    );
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
            let Some([min, max]) = ray else { continue };
            if seed.corner && min < max {
                push(
                    &mut lines,
                    OrthoSegment {
                        axis,
                        fixed: seed.fixed,
                        min,
                        max,
                    },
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
                push(
                    &mut lines,
                    OrthoSegment {
                        axis,
                        fixed: seed.fixed,
                        min,
                        max,
                    },
                )?;
            }
        }
    }
    sort(&mut lines, super::grid::line_order, work)?;
    work.visit(lines.len())?;
    lines.dedup();
    Ok(lines)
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

fn trace(
    axis: Axis,
    rects: &[Bounds],
    seeds: &mut Vec<Seed>,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    if seeds.is_empty() {
        return Ok(Vec::new());
    }
    sort(
        seeds,
        |a, b| {
            a.along
                .total_cmp(&b.along)
                .then_with(|| a.fixed.total_cmp(&b.fixed))
                .then(a.corner.cmp(&b.corner))
                .then(a.outward.cmp(&b.outward))
        },
        work,
    )?;
    work.visit(seeds.len())?;
    seeds.dedup_by(|a, b| {
        a.along.total_cmp(&b.along).is_eq()
            && a.fixed.total_cmp(&b.fixed).is_eq()
            && a.corner == b.corner
            && a.outward == b.outward
    });
    if rects.len() <= MAX_DIRECT_TRACE_RECTS {
        trace_direct(axis, rects, seeds, work)
    } else {
        trace_swept(axis, rects, seeds, work)
    }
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

fn row_of(fixed: &[f64], value: f64) -> usize {
    fixed
        .binary_search_by(|v| v.total_cmp(&value))
        .expect("known row")
}

fn trace_swept(
    axis: Axis,
    rects: &[Bounds],
    seeds: &[Seed],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    if seeds.is_empty() {
        return Ok(Vec::new());
    }
    work.charge(seeds.len())?;
    let mut fixed = reserved(seeds.len())?;
    fixed.extend(seeds.iter().map(|s| s.fixed));
    sort(&mut fixed, f64::total_cmp, work)?;
    work.visit(fixed.len())?;
    fixed.dedup_by(|a, b| a.total_cmp(b).is_eq());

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
        return trace_projected(&mut blocks, &fixed, seeds, work);
    }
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
        for (at, opens) in [(block.along[0], true), (block.along[1], false)] {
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
        |a, b| a.at.total_cmp(&b.at).then(a.opens.cmp(&b.opens)),
        work,
    )?;
    let mut rows = reserved(seeds.len())?;
    for seed in seeds {
        work.visit(lookup)?;
        rows.push(size + row_of(&fixed, seed.fixed));
    }
    for reverse in [false, true] {
        reset(&mut tree, cells, EMPTY, work)?;
        let mut next = 0;
        for idx in 0..seeds.len() {
            let i = if reverse { seeds.len() - 1 - idx } else { idx };
            let at = if reverse {
                -seeds[i].along
            } else {
                seeds[i].along
            };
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
            let (mut index, mut wall, mut blocked) = (rows[i], f64::NEG_INFINITY, false);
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

fn trace_projected(
    blocks: &mut [Block],
    fixed: &[f64],
    seeds: &[Seed],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    sort(blocks, |a, b| a.along[0].total_cmp(&b.along[0]), work)?;
    work.charge(fixed.len())?;
    let mut rows = filled(fixed.len(), Vec::<[f64; 2]>::new())?;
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
    let lookup = fixed.len().ilog2() as usize + 1;
    let mut rays = reserved(seeds.len())?;
    for seed in seeds {
        work.visit(lookup)?;
        let runs = &rows[row_of(fixed, seed.fixed)];
        work.visit(runs.len().checked_ilog2().unwrap_or_default() as usize + 1)?;
        let cursor = runs.partition_point(|r| r[1] <= seed.along);
        let left = cursor
            .checked_sub(1)
            .map_or(f64::NEG_INFINITY, |i| runs[i][1]);
        let right = runs.get(cursor).map_or(f64::INFINITY, |r| r[0]);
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
            let seeds: Vec<_> = [-5., 0., 5., 8., 10., 12., 15., 20.]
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
                trace_swept(axis, &walls, &seeds, &mut work).unwrap(),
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
        let seeds: Vec<_> = [0.0, 39.0, 40.0, 80.0]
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
            trace_swept(Axis::Horizontal, &walls, &seeds, &mut work).unwrap(),
            trace_direct(Axis::Horizontal, &walls, &seeds, &mut work).unwrap(),
        );
    }
}
