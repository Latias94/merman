mod grid;
mod sweep;
pub(super) use sweep::CorridorSeeds;

pub(super) use crate::geom::Bounds;
pub(super) use grid::{Grid, GridBuild, GridQuery, Node};

use super::{OrthoSegment, project, sort, zero};
use crate::geom::{Bvh, BvhEntry};
use crate::model::{Axis, Point, Rect};
use crate::work::{LayoutError, LayoutResult, Work, WorkError, reserved};
use std::ops::ControlFlow::{Break, Continue};

impl Bounds {
    pub(super) fn new(rect: Rect) -> LayoutResult<Self> {
        let bounds = Self::of(rect);
        let bounds = Self {
            x: bounds.x.map(zero),
            y: bounds.y.map(zero),
        };
        if rect.width < 0.0 || rect.height < 0.0 || !bounds.finite() {
            return Err(LayoutError::InvalidInput(
                "invalid orthogonal routing rectangle",
            ));
        }
        Ok(bounds)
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

    fn pad(self, margin: f64) -> Self {
        Self {
            x: [zero(self.x[0] - margin), zero(self.x[1] + margin)],
            y: [zero(self.y[0] - margin), zero(self.y[1] + margin)],
        }
    }
}

/// A static balanced box index for repeated visibility and channel queries.
pub(super) struct Obstacles {
    rects: Bvh<Bounds>,
    seeds: Option<SeedWalls>,
    margin: f64,
}

struct SeedWalls {
    by_role: Vec<Bounds>,
    guide_count: usize,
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
            Some(SeedWalls {
                by_role,
                guide_count,
            })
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
            .map(|body| body.pad(self.margin));
        Ok(self
            .rects
            .visit(|entry| -> LayoutResult<_> {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(bounds) => Continue(bounds.overlaps_strictly(area)),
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
        let along = |range: [f64; 2], from: f64, to: f64| {
            let [a, b] = range.map(|edge| (edge - from) / (to - from));
            [a.min(b), a.max(b)]
        };
        let visit = self.rects.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            Ok(match entry {
                BvhEntry::Node(bounds) => Continue(bounds.overlaps_strictly(area)),
                BvhEntry::Item(&wall) if wall.overlaps_strictly(area) => {
                    let [x0, x1] = along(wall.x, start.x, end.x);
                    let [y0, y1] = along(wall.y, start.y, end.y);
                    if x0.max(y0).max(0.0) < x1.min(y1).min(1.0) {
                        Break(())
                    } else {
                        Continue(true)
                    }
                }
                BvhEntry::Item(_) => Continue(true),
            })
        })?;
        Ok(visit.is_continue())
    }

    pub(super) fn window(&self, start: Point, end: Point, margin: f64) -> Option<Bounds> {
        let mut b = Bounds::between(start, end);
        if let Some(root) = self.rects.root_bounds() {
            b = b.union(root);
        }
        let outer = b.pad(margin);
        // Even a margin smaller than an ulp should make room on the outside.
        let x = [
            outer.x[0].min(b.x[0].next_down()),
            outer.x[1].max(b.x[1].next_up()),
        ];
        let y = [
            outer.y[0].min(b.y[0].next_down()),
            outer.y[1].max(b.y[1].next_up()),
        ];
        let bounds = Bounds { x, y };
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
        span: [f64; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<[f64; 2]>> {
        let mut run = FreeSpan { axis, across, span };
        let result = self.rects.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            Ok(match entry {
                BvhEntry::Node(bounds) => Continue(run.touches(bounds)),
                BvhEntry::Item(&rect) if run.touches(rect) => {
                    let ([lo, hi], _) = rect.project(axis);
                    if hi <= at {
                        run.span[0] = run.span[0].max(hi);
                    } else if at <= lo {
                        run.span[1] = run.span[1].min(lo);
                    } else {
                        return Ok(Break(()));
                    }
                    Continue(true)
                }
                BvhEntry::Item(_) => Continue(true),
            })
        })?;
        Ok(result.is_continue().then_some(run.span))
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
        for wall in self.blockers() {
            work.visit(1)?;
            if wall.x[0] <= area.x[1]
                && area.x[0] <= wall.x[1]
                && wall.y[0] <= area.y[1]
                && area.y[0] <= wall.y[1]
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn blockers(&self) -> &[Bounds] {
        self.seeds
            .as_ref()
            .map_or(&[], |seeds| &seeds.by_role[seeds.guide_count..])
    }

    pub(super) fn corridors(
        &self,
        mode: CorridorSeeds,
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<OrthoSegment>> {
        let walls = self.rects.items();
        sweep::corridors(self.guides(), walls, mode, work)
    }

    fn guides(&self) -> &[Bounds] {
        self.seeds.as_ref().map_or(self.rects.items(), |seeds| {
            &seeds.by_role[..seeds.guide_count]
        })
    }

    pub(super) fn with_grid_faces(
        &self,
        channels: &[OrthoSegment],
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<OrthoSegment>> {
        // Coalesce grid halos with a common cross section. Their overlap is already
        // blocked, so only the outside corners supply new turns. Keep the original
        // obstacle index for all visibility and preserve the measured channels.
        let guides = self.guides();
        work.charge(guides.len())?;
        let mut bands = reserved(guides.len())?;
        bands.extend_from_slice(guides);
        for axis in [Axis::Horizontal, Axis::Vertical] {
            sort(
                &mut bands,
                |a, b| {
                    let (u, v) = a.project(axis);
                    let (x, y) = b.project(axis);
                    v[0].total_cmp(&y[0])
                        .then_with(|| v[1].total_cmp(&y[1]))
                        .then_with(|| u[0].total_cmp(&x[0]))
                },
                work,
            )?;
            let mut kept = 0;
            for index in 0..bands.len() {
                work.visit(1)?;
                let next = bands[index];
                if kept > 0 {
                    let previous: &mut Bounds = &mut bands[kept - 1];
                    let (previous_run, previous_cross) = previous.project(axis);
                    let (next_run, next_cross) = next.project(axis);
                    if previous_cross == next_cross && next_run[0] < previous_run[1] {
                        *previous = previous.union(next);
                        continue;
                    }
                }
                bands[kept] = next;
                kept += 1;
            }
            bands.truncate(kept);
        }
        let mut faces = sweep::corridors(&bands, self.rects.items(), CorridorSeeds::Faces, work)?;
        work.charge(channels.len())?;
        faces
            .try_reserve(channels.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        faces.extend_from_slice(channels);
        Ok(faces)
    }

    pub(super) fn with_blocker_faces(
        &self,
        corridors: &[OrthoSegment],
        work: &mut Work<'_>,
    ) -> LayoutResult<Vec<OrthoSegment>> {
        // A blocker contributes its real faces. Midlines are a structural guide policy.
        // All original corridors were already clipped against both roles.
        let mut combined = sweep::corridors(
            self.blockers(),
            self.rects.items(),
            CorridorSeeds::Faces,
            work,
        )?;
        work.charge(corridors.len())?;
        combined
            .try_reserve(corridors.len())
            .map_err(|_| LayoutError::AllocationLimit)?;
        combined.extend_from_slice(corridors);
        Ok(combined)
    }
}

struct FreeSpan {
    axis: Axis,
    across: [f64; 2],
    span: [f64; 2],
}

impl FreeSpan {
    fn touches(&self, bounds: Bounds) -> bool {
        let ([lo, hi], [a, b]) = bounds.project(self.axis);
        a < self.across[1] && self.across[0] < b && lo < self.span[1] && self.span[0] < hi
    }
}
