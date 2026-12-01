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

#[derive(Clone, Copy)]
struct FaceSeed {
    fixed: f64,
    along: [f64; 2],
}

fn face_seed_order(a: &FaceSeed, b: &FaceSeed) -> std::cmp::Ordering {
    a.fixed
        .total_cmp(&b.fixed)
        .then_with(|| a.along[0].total_cmp(&b.along[0]))
        .then_with(|| a.along[1].total_cmp(&b.along[1]))
}

pub(super) fn corridors(
    guides: &[Bounds],
    rects: &[Bounds],
    mode: CorridorSeeds,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<OrthoSegment>> {
    let mut lines = Vec::new();
    if mode == CorridorSeeds::Faces && rects.len() > MAX_DIRECT_TRACE_RECTS {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            trace_faces(axis, guides, rects, &mut lines, work)?;
        }
        return Ok(lines);
    }
    let mut midlines = [Vec::new(), Vec::new()];
    if mode == CorridorSeeds::Centerlines && rects.len() > MAX_DIRECT_TRACE_RECTS {
        for axis in [Axis::Horizontal, Axis::Vertical] {
            trace_centerline_seeds(axis, guides, rects, &mut midlines[1 - axis_id(axis)], work)?;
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
                    let seg = OrthoSegment {
                        axis,
                        fixed: seed.fixed,
                        min,
                        max,
                    };
                    if lines.last() != Some(&seg) {
                        push(&mut lines, seg)?;
                    }
                }
            }
        }
        return Ok(lines);
    }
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
                let seg = OrthoSegment {
                    axis,
                    fixed: seed.fixed,
                    min,
                    max,
                };
                if lines.last() != Some(&seg) {
                    push(&mut lines, seg)?;
                }
            }
            let wall = [min, max][seed.outward];
            if include_midlines && wall.is_finite() && wall != seed.along {
                let fixed = zero(seed.along.midpoint(wall));
                if fixed != seed.along && fixed != wall {
                    let target = &mut midlines[1 - axis_id(axis)];
                    if target.last().is_none_or(|prev: &Seed| {
                        prev.fixed.total_cmp(&fixed).is_ne()
                            || prev.along.total_cmp(&seed.fixed).is_ne()
                    }) {
                        push(
                            target,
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
                let seg = OrthoSegment {
                    axis,
                    fixed: seed.fixed,
                    min,
                    max,
                };
                if lines.last() != Some(&seg) {
                    push(&mut lines, seg)?;
                }
            }
        }
    }
    if include_faces && include_midlines {
        sort(&mut lines, super::grid::line_order, work)?;
        work.visit(lines.len())?;
        lines.dedup();
    }
    Ok(lines)
}

fn trace_centerline_seeds(
    axis: Axis,
    guides: &[Bounds],
    rects: &[Bounds],
    out_midlines: &mut Vec<Seed>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if guides.is_empty() {
        return Ok(());
    }
    let mut faces = reserved(guides.len())?;
    for &r in guides {
        work.visit(1)?;
        let (along, fixed) = r.project(axis);
        faces.push(FaceSeed {
            fixed: zero(fixed[0].midpoint(fixed[1])),
            along,
        });
    }
    sort(&mut faces, face_seed_order, work)?;
    work.visit(faces.len())?;
    faces.dedup_by(|a, b| {
        a.fixed.total_cmp(&b.fixed).is_eq()
            && a.along[0].total_cmp(&b.along[0]).is_eq()
            && a.along[1].total_cmp(&b.along[1]).is_eq()
    });
    work.charge(faces.len())?;
    let mut fixed = Vec::new();
    let mut row_ends = Vec::new();
    for (i, face) in faces.iter().enumerate() {
        work.visit(1)?;
        if fixed
            .last()
            .is_none_or(|prev: &f64| prev.total_cmp(&face.fixed).is_ne())
        {
            if i != 0 {
                push(&mut row_ends, i)?;
            }
            push(&mut fixed, face.fixed)?;
        }
    }
    push(&mut row_ends, faces.len())?;

    let mut blocks = reserved(rects.len())?;
    let lookup = fixed.len().ilog2() as usize + 1;
    let (min_fixed, max_fixed) = (fixed[0], fixed[fixed.len() - 1]);
    let mut incidences = 0usize;
    for &r in rects {
        let (along, across) = r.project(axis);
        if across[1] <= min_fixed || across[0] >= max_fixed {
            work.visit(1)?;
            continue;
        }
        work.visit(lookup)?;
        let first = fixed.partition_point(|&x| x <= across[0]);
        if fixed.get(first).is_none_or(|&x| x >= across[1]) {
            continue;
        }
        let end = if fixed.get(first + 1).is_none_or(|&x| x >= across[1]) {
            work.visit(1)?;
            first + 1
        } else {
            work.visit(lookup)?;
            first + 1 + fixed[first + 1..].partition_point(|&x| x < across[1])
        };
        incidences = incidences.saturating_add(end - first);
        blocks.push(Block { along, first, end });
    }
    if blocks.is_empty() {
        return Ok(());
    }
    if incidences
        > faces
            .len()
            .saturating_mul(2)
            .saturating_add(blocks.len())
            .saturating_mul(4)
    {
        let mut seeds = reserved(
            faces
                .len()
                .checked_mul(2)
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        for face in &faces {
            work.visit(1)?;
            for (outward, along) in face.along.into_iter().enumerate() {
                seeds.push(Seed {
                    along,
                    fixed: face.fixed,
                    corner: false,
                    outward,
                });
            }
        }
        let rays = trace(axis, rects, &mut seeds, work)?;
        for (&seed, ray) in seeds.iter().zip(rays) {
            work.visit(1)?;
            let Some([min, max]) = ray else { continue };
            let wall = [min, max][seed.outward];
            if wall.is_finite() && wall != seed.along {
                let mid = zero(seed.along.midpoint(wall));
                if mid != seed.along && mid != wall {
                    push(
                        out_midlines,
                        Seed {
                            along: seed.fixed,
                            fixed: mid,
                            corner: false,
                            outward: 0,
                        },
                    )?;
                }
            }
        }
        return Ok(());
    }
    sort(&mut blocks, |a, b| a.along[0].total_cmp(&b.along[0]), work)?;
    work.charge(row_ends.len() + faces.len())?;
    let mut rows = filled(row_ends.len(), Vec::<[f64; 2]>::new())?;
    for block in &blocks {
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
    let mut emit = |row_y: f64, along: f64, wall: f64| -> LayoutResult<()> {
        if wall.is_finite() && wall != along {
            let mid = zero(along.midpoint(wall));
            if mid != along
                && mid != wall
                && out_midlines.last().is_none_or(|prev: &Seed| {
                    prev.fixed.total_cmp(&mid).is_ne() || prev.along.total_cmp(&row_y).is_ne()
                })
            {
                push(
                    out_midlines,
                    Seed {
                        along: row_y,
                        fixed: mid,
                        corner: false,
                        outward: 0,
                    },
                )?;
            }
        }
        Ok(())
    };
    let mut start = 0;
    for ((&y, runs), &end) in fixed.iter().zip(&rows).zip(&row_ends) {
        let mut cursor = 0;
        for face in &faces[start..end] {
            work.visit(1)?;
            let [a0, a1] = face.along;
            while cursor < runs.len() && runs[cursor][1] <= a0 {
                work.visit(1)?;
                cursor += 1;
            }
            let left0 = cursor
                .checked_sub(1)
                .map_or(f64::NEG_INFINITY, |i| runs[i][1]);
            let right0 = runs.get(cursor).map_or(f64::INFINITY, |r| r[0]);
            if a0 <= right0 {
                emit(y, a0, left0)?;
            }
            let mut c1 = cursor;
            while c1 < runs.len() && runs[c1][1] <= a1 {
                work.visit(1)?;
                c1 += 1;
            }
            let right1 = runs.get(c1).map_or(f64::INFINITY, |r| r[0]);
            if a1 <= right1 {
                emit(y, a1, right1)?;
            }
        }
        start = end;
    }
    Ok(())
}

fn trace_faces(
    axis: Axis,
    guides: &[Bounds],
    rects: &[Bounds],
    lines: &mut Vec<OrthoSegment>,
    work: &mut Work<'_>,
) -> LayoutResult<()> {
    if guides.is_empty() {
        return Ok(());
    }
    let count = guides
        .len()
        .checked_mul(2)
        .ok_or(WorkError::ArithmeticOverflow)?;
    let mut faces = reserved(count)?;
    for &r in guides {
        work.visit(1)?;
        let (along, fixed) = r.project(axis);
        faces.push(FaceSeed {
            fixed: fixed[0],
            along,
        });
        faces.push(FaceSeed {
            fixed: fixed[1],
            along,
        });
    }
    sort(&mut faces, face_seed_order, work)?;
    work.visit(faces.len())?;
    faces.dedup_by(|a, b| {
        a.fixed.total_cmp(&b.fixed).is_eq()
            && a.along[0].total_cmp(&b.along[0]).is_eq()
            && a.along[1].total_cmp(&b.along[1]).is_eq()
    });
    work.charge(faces.len())?;
    let mut fixed = Vec::new();
    let mut row_ends = Vec::new();
    for (i, face) in faces.iter().enumerate() {
        work.visit(1)?;
        if fixed
            .last()
            .is_none_or(|prev: &f64| prev.total_cmp(&face.fixed).is_ne())
        {
            if i != 0 {
                push(&mut row_ends, i)?;
            }
            push(&mut fixed, face.fixed)?;
        }
    }
    push(&mut row_ends, faces.len())?;

    let mut blocks = reserved(rects.len())?;
    let lookup = fixed.len().ilog2() as usize + 1;
    let (min_fixed, max_fixed) = (fixed[0], fixed[fixed.len() - 1]);
    let mut incidences = 0usize;
    for &r in rects {
        let (along, across) = r.project(axis);
        if across[1] <= min_fixed || across[0] >= max_fixed {
            work.visit(1)?;
            continue;
        }
        work.visit(lookup)?;
        let first = fixed.partition_point(|&x| x <= across[0]);
        if fixed.get(first).is_none_or(|&x| x >= across[1]) {
            continue;
        }
        let end = if fixed.get(first + 1).is_none_or(|&x| x >= across[1]) {
            work.visit(1)?;
            first + 1
        } else {
            work.visit(lookup)?;
            first + 1 + fixed[first + 1..].partition_point(|&x| x < across[1])
        };
        incidences = incidences.saturating_add(end - first);
        blocks.push(Block { along, first, end });
    }
    if blocks.is_empty() {
        for &y in &fixed {
            work.visit(1)?;
            let seg = OrthoSegment {
                axis,
                fixed: y,
                min: f64::NEG_INFINITY,
                max: f64::INFINITY,
            };
            if lines.last() != Some(&seg) {
                push(lines, seg)?;
            }
        }
        return Ok(());
    }
    if incidences
        > faces
            .len()
            .saturating_mul(2)
            .saturating_add(blocks.len())
            .saturating_mul(4)
    {
        let mut seeds = reserved(
            faces
                .len()
                .checked_mul(2)
                .ok_or(WorkError::ArithmeticOverflow)?,
        )?;
        for face in &faces {
            work.visit(1)?;
            for along in face.along {
                seeds.push(Seed {
                    along,
                    fixed: face.fixed,
                    corner: true,
                    outward: 0,
                });
            }
        }
        let rays = trace(axis, rects, &mut seeds, work)?;
        for (&seed, ray) in seeds.iter().zip(rays) {
            work.visit(1)?;
            if let Some([min, max]) = ray
                && min < max
            {
                let seg = OrthoSegment {
                    axis,
                    fixed: seed.fixed,
                    min,
                    max,
                };
                if lines.last() != Some(&seg) {
                    push(lines, seg)?;
                }
            }
        }
        return Ok(());
    }
    sort(&mut blocks, |a, b| a.along[0].total_cmp(&b.along[0]), work)?;
    work.charge(row_ends.len() + faces.len())?;
    let mut rows = filled(row_ends.len(), Vec::<[f64; 2]>::new())?;
    for block in &blocks {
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
    let mut start = 0;
    for ((&y, runs), &end) in fixed.iter().zip(&rows).zip(&row_ends) {
        let row_start = lines.len();
        let mut row_unsorted = false;
        let mut cursor = 0;
        for face in &faces[start..end] {
            work.visit(1)?;
            let [a0, a1] = face.along;
            while cursor < runs.len() && runs[cursor][1] <= a0 {
                work.visit(1)?;
                cursor += 1;
            }
            let left0 = cursor
                .checked_sub(1)
                .map_or(f64::NEG_INFINITY, |i| runs[i][1]);
            let right0 = runs.get(cursor).map_or(f64::INFINITY, |r| r[0]);
            if a0 <= right0 {
                if left0 < right0 {
                    let seg = OrthoSegment {
                        axis,
                        fixed: y,
                        min: left0,
                        max: right0,
                    };
                    if lines[row_start..].last() != Some(&seg) {
                        if lines[row_start..]
                            .last()
                            .is_some_and(|prev| prev.min > seg.min)
                        {
                            row_unsorted = true;
                        }
                        push(lines, seg)?;
                    }
                }
                if a1 <= right0 {
                    continue;
                }
            } else if a1 < runs[cursor][1] {
                continue;
            }
            let mut c1 = cursor + usize::from(a0 > right0);
            while c1 < runs.len() && runs[c1][1] <= a1 {
                work.visit(1)?;
                c1 += 1;
            }
            let left1 = c1.checked_sub(1).map_or(f64::NEG_INFINITY, |i| runs[i][1]);
            let right1 = runs.get(c1).map_or(f64::INFINITY, |r| r[0]);
            if a1 <= right1 && left1 < right1 {
                let seg = OrthoSegment {
                    axis,
                    fixed: y,
                    min: left1,
                    max: right1,
                };
                if lines[row_start..].last() != Some(&seg) {
                    if lines[row_start..]
                        .last()
                        .is_some_and(|prev| prev.min > seg.min)
                    {
                        row_unsorted = true;
                    }
                    push(lines, seg)?;
                }
            }
        }
        if row_unsorted {
            sort(&mut lines[row_start..], super::grid::line_order, work)?;
            let mut written = row_start;
            for read in row_start..lines.len() {
                work.visit(1)?;
                if written == row_start || lines[read] != lines[written - 1] {
                    lines[written] = lines[read];
                    written += 1;
                }
            }
            lines.truncate(written);
        }
        start = end;
    }
    Ok(())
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

fn seed_order(a: &Seed, b: &Seed) -> std::cmp::Ordering {
    a.fixed
        .total_cmp(&b.fixed)
        .then_with(|| a.along.total_cmp(&b.along))
        .then(a.corner.cmp(&b.corner))
        .then(a.outward.cmp(&b.outward))
}

fn trace(
    axis: Axis,
    rects: &[Bounds],
    seeds: &mut Vec<Seed>,
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    if seeds.is_empty() {
        return Ok(Vec::new());
    }
    sort(seeds, seed_order, work)?;
    work.visit(seeds.len())?;
    seeds.dedup_by(|a, b| {
        a.fixed.total_cmp(&b.fixed).is_eq()
            && a.along.total_cmp(&b.along).is_eq()
            && a.corner == b.corner
            && a.outward == b.outward
    });
    if rects.len() <= MAX_DIRECT_TRACE_RECTS {
        trace_direct(axis, rects, seeds, work)
    } else {
        trace_sorted(axis, rects, seeds, work)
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
    'seed: for (i, seed) in seeds.iter().enumerate() {
        if i > 0
            && seeds[i - 1].fixed.total_cmp(&seed.fixed).is_eq()
            && seeds[i - 1].along.total_cmp(&seed.along).is_eq()
        {
            work.visit(1)?;
            rays.push(rays[i - 1]);
            continue;
        }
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

#[cfg(test)]
fn trace_swept(
    axis: Axis,
    rects: &[Bounds],
    seeds: &[Seed],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    if seeds.is_empty() {
        return Ok(Vec::new());
    }
    let mut order: Vec<usize> = (0..seeds.len()).collect();
    order.sort_by(|&a, &b| seed_order(&seeds[a], &seeds[b]).then(a.cmp(&b)));
    let sorted: Vec<Seed> = order.iter().map(|&i| seeds[i]).collect();
    let sorted_rays = trace_sorted(axis, rects, &sorted, work)?;
    let mut rays = vec![None; seeds.len()];
    for (pos, &orig) in order.iter().enumerate() {
        rays[orig] = sorted_rays[pos];
    }
    Ok(rays)
}

/// Traces rays for `seeds` already sorted by `(fixed, along)`.
fn trace_sorted(
    axis: Axis,
    rects: &[Bounds],
    seeds: &[Seed],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    if seeds.is_empty() {
        return Ok(Vec::new());
    }
    work.charge(seeds.len())?;
    let mut fixed = Vec::new();
    let mut row_ends = Vec::new();
    for (i, seed) in seeds.iter().enumerate() {
        work.visit(1)?;
        if fixed
            .last()
            .is_none_or(|prev: &f64| prev.total_cmp(&seed.fixed).is_ne())
        {
            if i != 0 {
                push(&mut row_ends, i)?;
            }
            push(&mut fixed, seed.fixed)?;
        }
    }
    push(&mut row_ends, seeds.len())?;

    let mut blocks = reserved(rects.len())?;
    let lookup = fixed.len().ilog2() as usize + 1;
    let (min_fixed, max_fixed) = (fixed[0], fixed[fixed.len() - 1]);
    let mut incidences = 0usize;
    for &r in rects {
        let (along, across) = r.project(axis);
        if across[1] <= min_fixed || across[0] >= max_fixed {
            work.visit(1)?;
            continue;
        }
        work.visit(lookup)?;
        let first = fixed.partition_point(|&x| x <= across[0]);
        if fixed.get(first).is_none_or(|&x| x >= across[1]) {
            continue;
        }
        let end = if fixed.get(first + 1).is_none_or(|&x| x >= across[1]) {
            work.visit(1)?;
            first + 1
        } else {
            work.visit(lookup)?;
            first + 1 + fixed[first + 1..].partition_point(|&x| x < across[1])
        };
        incidences = incidences.saturating_add(end - first);
        blocks.push(Block { along, first, end });
    }
    if blocks.is_empty() {
        work.charge(seeds.len())?;
        return filled(seeds.len(), Some([f64::NEG_INFINITY, f64::INFINITY]));
    }
    if incidences <= seeds.len().saturating_add(blocks.len()).saturating_mul(4) {
        return trace_projected(&mut blocks, &row_ends, seeds, work);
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
    work.charge(
        seeds
            .len()
            .checked_mul(3)
            .ok_or(WorkError::ArithmeticOverflow)?,
    )?;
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
    let mut start = 0;
    for (row_id, &end) in row_ends.iter().enumerate() {
        rows.resize(end, size + row_id);
        let _ = start;
        start = end;
    }
    let mut by_along = reserved(seeds.len())?;
    by_along.extend(0..seeds.len());
    sort(
        &mut by_along,
        |&a, &b| seeds[a].along.total_cmp(&seeds[b].along).then(a.cmp(&b)),
        work,
    )?;
    for reverse in [false, true] {
        reset(&mut tree, cells, EMPTY, work)?;
        let mut next = 0;
        for idx in 0..by_along.len() {
            let i = if reverse {
                by_along[by_along.len() - 1 - idx]
            } else {
                by_along[idx]
            };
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
    row_ends: &[usize],
    seeds: &[Seed],
    work: &mut Work<'_>,
) -> LayoutResult<Vec<Option<[f64; 2]>>> {
    sort(blocks, |a, b| a.along[0].total_cmp(&b.along[0]), work)?;
    work.charge(row_ends.len() + seeds.len())?;
    let mut rows = filled(row_ends.len(), Vec::<[f64; 2]>::new())?;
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
    let mut start = 0;
    for (runs, &end) in rows.iter().zip(row_ends) {
        let mut cursor = 0;
        for seed in &seeds[start..end] {
            work.visit(1)?;
            while cursor < runs.len() && runs[cursor][1] <= seed.along {
                work.visit(1)?;
                cursor += 1;
            }
            let left = cursor
                .checked_sub(1)
                .map_or(f64::NEG_INFINITY, |i| runs[i][1]);
            let right = runs.get(cursor).map_or(f64::INFINITY, |r| r[0]);
            rays.push((seed.along <= right).then_some([left, right]));
        }
        start = end;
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

    #[test]
    fn trace_faces_does_not_compare_first_vertical_row_against_horizontal_tail() {
        // Construct > MAX_DIRECT_TRACE_RECTS (16) walls where the last horizontal face
        // shares its fixed coordinate with the first vertical face (x == y == 0.0),
        // exercising the row_start guard in trace_faces across axes.
        let mut walls = Vec::new();
        for i in 0..20 {
            let x = f64::from(i) * 10.0;
            walls.push(Bounds {
                x: [x, x + 4.0],
                y: [-20.0, 0.0],
            });
        }
        let mut control = NoopWorkControl;
        let mut work = Work::new(&mut control);
        let lines = corridors(&walls, &walls, CorridorSeeds::Faces, &mut work).unwrap();
        let split = lines.partition_point(|l| l.axis == Axis::Horizontal);
        assert!(split > 0 && split < lines.len());
        for slice in [&lines[..split], &lines[split..]] {
            assert!(
                slice
                    .windows(2)
                    .all(|w| super::super::grid::line_order(&w[0], &w[1]).is_le())
            );
        }
    }
}
