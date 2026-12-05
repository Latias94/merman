mod grid;
mod sweep;
pub(super) use sweep::CorridorSeeds;

pub(super) use crate::geom::Bounds;
pub(super) use grid::{Grid, GridBuild, GridQuery, Node};

use super::{OrthoSegment, project, sort, zero};
use crate::geom::{Bvh, BvhEntry};
use crate::model::{Axis, Point, Rect};
use crate::work::{LayoutError, LayoutResult, Work, WorkError, push, reserved};
use std::cell::{Cell, OnceCell};
use std::ops::ControlFlow::{Break, Continue};

impl Bounds {
    pub(super) fn new(rect: Rect) -> LayoutResult<Self> {
        let b = Self::checked_rect(rect)?;
        Ok(Self {
            x: b.x.map(zero),
            y: b.y.map(zero),
        })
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

#[derive(Clone, Copy)]
struct SpanQuery {
    axis: Axis,
    at: f64,
    across: [f64; 2],
    span: [f64; 2],
}

impl SpanQuery {
    fn touches(self, bounds: Bounds) -> bool {
        let ([lo, hi], [a, b]) = bounds.project(self.axis);
        a < self.across[1] && self.across[0] < b && lo < self.span[1] && self.span[0] < hi
    }

    fn clip(&mut self, bounds: Bounds) -> bool {
        let ([lo, hi], _) = bounds.project(self.axis);
        if hi <= self.at {
            self.span[0] = self.span[0].max(hi);
        } else if self.at <= lo {
            self.span[1] = self.span[1].min(lo);
        } else {
            return false;
        }
        true
    }
}

/// A static balanced box index for repeated visibility and channel queries.
pub(super) struct Obstacles {
    rects: Bvh<Bounds>,
    seeds: Option<(Vec<Bounds>, usize)>,
    blocker_index: OnceCell<Bvh<Bounds>>,
    queried_blockers: Cell<bool>,
    #[cfg(feature = "grid")]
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
                        return Err(LayoutError::Precision("orthogonal obstacle halo overflow"));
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
            blocker_index: OnceCell::new(),
            queried_blockers: Cell::new(false),
            #[cfg(feature = "grid")]
            margin,
        })
    }

    #[cfg(feature = "grid")]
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

    #[cfg(feature = "grid")]
    pub(super) fn orthogonal_legs_are_clear(
        &self,
        legs: &[Bounds],
        work: &mut Work<'_>,
    ) -> LayoutResult<bool> {
        Ok(self
            .rects
            .visit(|entry| -> LayoutResult<_> {
                work.visit(1)?;
                let bounds = match entry {
                    BvhEntry::Node(bounds) | BvhEntry::Item(&bounds) => bounds,
                };
                let intersects = legs.iter().any(|&leg| bounds.overlaps_strictly(leg));
                Ok(match entry {
                    BvhEntry::Node(_) => Continue(intersects),
                    BvhEntry::Item(_) if intersects => Break(()),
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

    /// Clips a small batch of terminal rays in one walk. As each free span shrinks,
    /// its original anchor stays inside it and farther obstacles can be pruned.
    pub(super) fn rays(
        &self,
        seeds: &[(Axis, Point)],
        bounds: Bounds,
        work: &mut Work<'_>,
    ) -> LayoutResult<[Option<OrthoSegment>; 8]> {
        let query = |(axis, point)| {
            let (at, fixed) = project(axis, point);
            SpanQuery {
                axis,
                at,
                across: [fixed; 2],
                span: bounds.project(axis).0,
            }
        };
        let mut spans = [None; 8];
        for (span, &seed) in spans.iter_mut().zip(seeds) {
            *span = Some(query(seed));
        }
        self.clip_spans(&mut spans[..seeds.len()], work)?;
        Ok(spans.map(|span| {
            span.map(
                |SpanQuery {
                     axis,
                     across: [fixed, _],
                     span: [min, max],
                     ..
                 }| {
                    OrthoSegment {
                        axis,
                        fixed,
                        min,
                        max,
                    }
                },
            )
        }))
    }

    #[cfg(any(test, feature = "grid", feature = "orthogonal-refinement"))]
    pub(super) fn free_span(
        &self,
        axis: Axis,
        at: f64,
        across: [f64; 2],
        span: [f64; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<Option<[f64; 2]>> {
        let mut query = Some(SpanQuery {
            axis,
            at,
            across,
            span,
        });
        self.clip_spans(std::slice::from_mut(&mut query), work)?;
        Ok(query.map(|query| query.span))
    }

    fn clip_spans(&self, spans: &mut [Option<SpanQuery>], work: &mut Work<'_>) -> LayoutResult<()> {
        let mut remaining = spans.len();
        let _ = self.rects.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            Ok(match entry {
                BvhEntry::Node(bounds) => {
                    Continue(spans.iter().flatten().any(|span| span.touches(bounds)))
                }
                BvhEntry::Item(&rect) => {
                    for span in &mut *spans {
                        if let Some(query) = span
                            && query.touches(rect)
                            && !query.clip(rect)
                        {
                            *span = None;
                            remaining -= 1;
                        }
                    }
                    if remaining == 0 {
                        Break(())
                    } else {
                        Continue(true)
                    }
                }
            })
        })?;
        Ok(())
    }

    /// Collects the open interiors that cut either parallel side of a routing frame.
    fn frame_blockers(
        &self,
        bounds: Bounds,
        blocked: &mut [[Vec<[f64; 2]>; 2]; 2],
        work: &mut Work<'_>,
    ) -> LayoutResult<()> {
        let _ = self.rects.visit(|entry| -> LayoutResult<_> {
            work.visit(1)?;
            let rect = match entry {
                BvhEntry::Node(rect) | BvhEntry::Item(&rect) => rect,
            };
            let cuts = [Axis::Horizontal, Axis::Vertical].map(|axis| {
                let ([min, max], sides) = bounds.project(axis);
                let ([a, b], [lo, hi]) = rect.project(axis);
                sides.map(|fixed| a < max && min < b && lo < fixed && fixed < hi)
            });
            if matches!(entry, BvhEntry::Item(_)) {
                for (axis, (sides, cuts)) in blocked.iter_mut().zip(cuts).enumerate() {
                    let along = if axis == 0 { rect.x } else { rect.y };
                    for (list, cut) in sides.iter_mut().zip(cuts) {
                        if cut {
                            push(list, along)?;
                        }
                    }
                }
            }
            Ok(Continue(cuts.into_iter().flatten().any(|cut| cut)))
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
        let blockers = self.blockers();
        if blockers.len() <= 8 || !self.queried_blockers.replace(true) {
            for &wall in blockers {
                work.visit(1)?;
                if area.overlaps(wall) {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        let index = if let Some(index) = self.blocker_index.get() {
            index
        } else {
            work.charge(blockers.len())?;
            let mut items = reserved(blockers.len())?;
            for chunk in blockers.chunks(512) {
                work.check()?;
                items.extend_from_slice(chunk);
            }
            let index = Bvh::from_bounds(items, work)?;
            self.blocker_index.get_or_init(|| index)
        };
        Ok(index
            .visit(|entry| -> LayoutResult<_> {
                work.visit(1)?;
                Ok(match entry {
                    BvhEntry::Node(bounds) => Continue(area.overlaps(bounds)),
                    BvhEntry::Item(&wall) if area.overlaps(wall) => Break(()),
                    BvhEntry::Item(_) => Continue(true),
                })
            })?
            .is_break())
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
