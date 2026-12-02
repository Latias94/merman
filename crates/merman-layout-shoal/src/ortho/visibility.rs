mod grid;
mod sweep;
pub(super) use sweep::CorridorSeeds;

pub(super) use crate::geom::Bounds;
pub(super) use grid::{Grid, GridBuild, GridQuery, Node};

use super::{OrthoSegment, project, sort, zero};
use crate::geom::{Bvh, BvhEntry};
use crate::model::{Axis, Point, Rect};
use crate::work::{LayoutError, LayoutResult, Work, WorkError, push, reserved};
use std::ops::ControlFlow::{Break, Continue};

impl Bounds {
    pub(super) fn new(rect: Rect) -> LayoutResult<Self> {
        let b = Self::of(rect);
        let b = Self {
            x: b.x.map(zero),
            y: b.y.map(zero),
        };
        if rect.width < 0.0 || rect.height < 0.0 || !b.finite() {
            return Err(LayoutError::InvalidInput(
                "invalid orthogonal routing rectangle",
            ));
        }
        Ok(b)
    }

    pub(super) fn contains(self, point: Point) -> bool {
        self.x[0] <= point.x && point.x <= self.x[1] && self.y[0] <= point.y && point.y <= self.y[1]
    }

    pub(super) fn project(self, axis: Axis) -> ([f64; 2], [f64; 2]) {
        match axis {
            Axis::Horizontal => (self.x, self.y),
            Axis::Vertical => (self.y, self.x),
        }
    }

    pub(crate) fn pad(self, margin: f64) -> Self {
        Self {
            x: [zero(self.x[0] - margin), zero(self.x[1] + margin)],
            y: [zero(self.y[0] - margin), zero(self.y[1] + margin)],
        }
    }
}

/// A static balanced box index for repeated visibility and channel queries.
pub(super) struct Obstacles {
    rects: Bvh<Bounds>,
    seeds: Option<(Vec<Bounds>, usize)>,
    margin: f64,
}

impl Obstacles {
    pub(super) fn new(
        guides: &[Rect],
        blockers: &[Rect],
        margin: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<Self> {
        let count = guides
            .len()
            .checked_add(blockers.len())
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(count)?;
        let mut rects = reserved(count)?;
        let append =
            |rects: &mut Vec<_>, walls: &[Rect], work: &mut Work<'_>| -> LayoutResult<()> {
                for &r in walls {
                    work.visit(1)?;
                    let r = Bounds::new(r)?.pad(margin);
                    if !r.finite() {
                        return Err(LayoutError::InvalidInput(
                            "orthogonal obstacle halo overflow",
                        ));
                    }
                    if r.has_area() {
                        rects.push(r);
                    }
                }
                Ok(())
            };
        append(&mut rects, guides, work)?;
        let guide_count = rects.len();
        append(&mut rects, blockers, work)?;
        let seeds = if rects.len() == guide_count {
            None
        } else {
            work.charge(rects.len())?;
            let mut by_role = reserved(rects.len())?;
            by_role.extend_from_slice(&rects);
            Some((by_role, guide_count))
        };
        Ok(Self {
            rects: Bvh::from_bounds(rects, work)?,
            seeds,
            margin,
        })
    }

    pub(super) fn area_is_clear(
        &self,
        area: Bounds,
        terminal: Option<Rect>,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let ignored = terminal
            .map(Bounds::new)
            .transpose()?
            .map(|b| b.pad(self.margin));
        Ok(self
            .rects
            .visit(|entry| -> LayoutResult<_> {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(b) => Continue(b.overlaps_strictly(area)),
                    BvhEntry::Item(&wall)
                        if ignored != Some(wall) && wall.overlaps_strictly(area) =>
                    {
                        Break(())
                    }
                    BvhEntry::Item(_) => Continue(true),
                })
            })?
            .is_continue())
    }

    pub(super) fn diagonal_is_clear(
        &self,
        start: Point,
        end: Point,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let area = Bounds::between(start, end);
        Ok(self
            .rects
            .visit(|entry| -> LayoutResult<_> {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(b) => Continue(b.overlaps_strictly(area)),
                    BvhEntry::Item(&wall) if wall.intersects_segment(start, end, true) => Break(()),
                    BvhEntry::Item(_) => Continue(true),
                })
            })?
            .is_continue())
    }

    pub(super) fn window(&self, start: Point, end: Point, margin: f64) -> Option<Bounds> {
        let mut b = Bounds::between(start, end);
        if let Some(root) = self.rects.root_bounds() {
            b = b.union(root);
        }
        let outer = b.pad(margin);
        let expand = |[lo, hi]: [f64; 2], [padded_lo, padded_hi]: [f64; 2]| {
            [
                padded_lo.min(lo.next_down()).max(-f64::MAX),
                padded_hi.max(hi.next_up()).min(f64::MAX),
            ]
        };
        let bounds = Bounds {
            x: expand(b.x, outer.x),
            y: expand(b.y, outer.y),
        };
        bounds.finite().then_some(bounds)
    }

    pub(super) fn rays(
        &self,
        point: Point,
        bounds: Bounds,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<[OrthoSegment; 2]>> {
        let Some(h) = self.ray(Axis::Horizontal, point, bounds, work)? else {
            return Ok(None);
        };
        let Some(v) = self.ray(Axis::Vertical, point, bounds, work)? else {
            return Ok(None);
        };
        Ok(Some([h, v]))
    }

    pub(super) fn ray(
        &self,
        axis: Axis,
        point: Point,
        bounds: Bounds,
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<OrthoSegment>> {
        let (along, fixed) = project(axis, point);
        Ok(self
            .free_span(axis, along, [fixed; 2], bounds.project(axis).0, work)?
            .map(|[min, max]| OrthoSegment {
                axis,
                fixed,
                min,
                max,
            }))
    }

    pub(super) fn free_span(
        &self,
        axis: Axis,
        at: f64,
        across: [f64; 2],
        mut span: [f64; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<[f64; 2]>> {
        let touches = |b: Bounds, span: [f64; 2]| {
            let ([lo, hi], [a, c]) = b.project(axis);
            a < across[1] && across[0] < c && lo < span[1] && span[0] < hi
        };
        let result = self.rects.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            Ok(match entry {
                BvhEntry::Node(b) => Continue(touches(b, span)),
                BvhEntry::Item(&rect) if touches(rect, span) => {
                    let ([lo, hi], _) = rect.project(axis);
                    if hi <= at {
                        span[0] = span[0].max(hi);
                    } else if at <= lo {
                        span[1] = span[1].min(lo);
                    } else {
                        return Ok(Break(()));
                    }
                    Continue(true)
                }
                BvhEntry::Item(_) => Continue(true),
            })
        })?;
        Ok(result.is_continue().then_some(span))
    }

    /// Collects the open interiors that cut either parallel side of a routing frame.
    fn frame_blockers(
        &self,
        bounds: Bounds,
        axis: Axis,
        blocked: &mut [Vec<[f64; 2]>; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let ([min, max], sides) = bounds.project(axis);
        let _ = self.rects.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            let rect = match entry {
                BvhEntry::Node(rect) | BvhEntry::Item(&rect) => rect,
            };
            let ([a, b], [lo, hi]) = rect.project(axis);
            let cuts = sides.map(|fixed| a < max && min < b && lo < fixed && fixed < hi);
            if matches!(entry, BvhEntry::Item(_)) {
                for (list, cut) in blocked.iter_mut().zip(cuts) {
                    if cut {
                        push(list, [a, b])?;
                    }
                }
            }
            Ok(Continue(cuts[0] || cuts[1]))
        })?;
        Ok(())
    }

    pub(super) fn has_blockers(&self) -> bool {
        self.seeds.is_some()
    }

    pub(super) fn has_blocker_near(
        &self,
        start: Point,
        end: Point,
        slack: f64,
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        let area = Bounds::between(start, end).pad(slack);
        for &wall in self.blockers() {
            work.visit(1)?;
            if area.overlaps(wall) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn guides(&self) -> &[Bounds] {
        self.seeds
            .as_ref()
            .map_or(self.rects.items(), |(r, n)| &r[..*n])
    }

    fn blockers(&self) -> &[Bounds] {
        self.seeds.as_ref().map_or(&[], |(r, n)| &r[*n..])
    }

    pub(super) fn corridors(
        &self,
        mode: CorridorSeeds,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<OrthoSegment>> {
        sweep::corridors(self.guides(), self.rects.items(), mode, work)
    }

    fn append_faces(
        &self,
        walls: &[Bounds],
        base: &[OrthoSegment],
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<OrthoSegment>> {
        let mut combined = sweep::corridors(walls, self.rects.items(), CorridorSeeds::Faces, work)?;
        work.charge(base.len())?;
        combined
            .try_reserve(base.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        combined.extend_from_slice(base);
        Ok(combined)
    }

    fn merged_guide_bands(&self, extra: usize, work: &mut Work<'_>) -> LayoutResult<Vec<Bounds>> {
        let guides = self.guides();
        let cap = guides
            .len()
            .checked_add(extra)
            .ok_or(WorkError::ArithmeticOverflow)?;
        work.charge(cap)?;
        let mut bands = reserved(cap)?;
        bands.extend_from_slice(guides);
        for axis in [Axis::Horizontal, Axis::Vertical] {
            sort(
                &mut bands,
                |a, b| {
                    let ((u, v), (x, y)) = (a.project(axis), b.project(axis));
                    v[0].total_cmp(&y[0])
                        .then_with(|| v[1].total_cmp(&y[1]))
                        .then_with(|| u[0].total_cmp(&x[0]))
                },
                work,
            )?;
            let mut kept = 0;
            for i in 0..bands.len() {
                work.visit(1)?;
                let next = bands[i];
                if kept > 0 {
                    let prev = &mut bands[kept - 1];
                    let ((pr, pc), (nr, nc)) = (prev.project(axis), next.project(axis));
                    if pc == nc && nr[0] < pr[1] {
                        *prev = prev.union(next);
                        continue;
                    }
                }
                bands[kept] = next;
                kept += 1;
            }
            bands.truncate(kept);
        }
        Ok(bands)
    }

    pub(super) fn with_grid_faces(
        &self,
        channels: &[OrthoSegment],
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<OrthoSegment>> {
        let bands = self.merged_guide_bands(0, work)?;
        self.append_faces(&bands, channels, work)
    }

    pub(super) fn with_all_grid_faces(
        &self,
        channels: &[OrthoSegment],
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<OrthoSegment>> {
        let blockers = self.blockers();
        let mut bands = self.merged_guide_bands(blockers.len(), work)?;
        bands.extend_from_slice(blockers);
        self.append_faces(&bands, channels, work)
    }

    pub(super) fn with_blocker_faces(
        &self,
        corridors: &[OrthoSegment],
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<OrthoSegment>> {
        self.append_faces(self.blockers(), corridors, work)
    }
}
