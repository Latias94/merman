use std::ops::ControlFlow::{Break, Continue};

use kurbo::{BezPath, Line, ParamCurve, ParamCurveNearest, PathSeg, Point, Rect, Vec2};
use merman_layout_shoal::card_grid::CardGridGeometryProfile;
use merman_layout_shoal::geom::{Bounds, BoundsIndex, Bvh, BvhEntry};
use merman_render_core::text::line_break::split_mermaid_common_br_lines;
use merman_render_graph::c4::{
    C4PaintedShaft as PaintedShaft, C4ShaftSegment as ShaftSegment, C4TextBlockLayout,
    SHAFT_CLEARANCE, measure_c4_relation_label,
};

use super::super::{C4Measurement, c4_relation_markers};
use crate::Result;
use crate::graph_layout::canonical::CanonicalPaintedEdge;
use crate::graph_layout::ir::Size;
use crate::layout_work::OperationLayoutWorkControl;
use crate::model::{Bounds as DiagramBounds, C4RelLayout, LayoutPoint};

// A substituted font can move the visible center within the reserved ink clearance.
// That displacement may increase the host distance and decrease the neighbor distance.
const OWNERSHIP_CLEARANCE: f64 = 2.0 * SHAFT_CLEARANCE;

#[derive(Debug)]
pub(super) struct PlacedRelationLabel {
    pub(super) origin: LayoutPoint,
    pub(super) ink: Rect,
    pub(super) cutout: Rect,
    pub(super) reference: Option<Box<C4TextBlockLayout>>,
    preferred_offset: Vec2,
}

impl PlacedRelationLabel {
    fn translate(&mut self, shift: Vec2) {
        self.ink = self.ink + shift;
        self.cutout = self.cutout + shift;
        self.origin.x += shift.x;
        self.origin.y += shift.y;
    }
}

/// Bounds relative to the common SVG text origin and the author's preferred displacement.
#[derive(Clone, Copy)]
pub(super) struct RelationLabel {
    ink: Rect,
    cutout: Rect,
    offset: Vec2,
}

impl RelationLabel {
    pub(super) fn prepare(rel: &mut C4RelLayout, ctx: &C4Measurement<'_>) -> Result<Option<Self>> {
        // Natural and fitted captions both need the italic glyph overhang.
        Ok(
            measure_c4_relation_label(rel, ctx, true)?.map(|(cutout, offset)| Self {
                ink: ctx.typography.routed_caption_footprint(cutout),
                cutout,
                offset,
            }),
        )
    }

    pub(super) fn size(&self) -> Size {
        Size {
            width: self.ink.width(),
            height: self.ink.height(),
        }
    }

    pub(super) fn place(&self, center: Point) -> PlacedRelationLabel {
        let origin = center - self.ink.center().to_vec2();
        PlacedRelationLabel {
            origin: LayoutPoint {
                x: origin.x,
                y: origin.y,
            },
            ink: self.ink + origin.to_vec2(),
            cutout: self.cutout + origin.to_vec2(),
            reference: None,
            preferred_offset: self.offset,
        }
    }
}

fn shaft_intersects(segment: &ShaftSegment, rect: Rect) -> bool {
    if !rects_touch(segment.bounds, rect) {
        return false;
    }
    if rect.contains(segment.path.start()) || rect.contains(segment.path.end()) {
        return true;
    }
    if let PathSeg::Line(line) = segment.path
        && (line.p0.x == line.p1.x || line.p0.y == line.p1.y)
    {
        // For a straight axis-aligned leg the bounds test is exact, including contact.
        return true;
    }
    let corners = [
        Point::new(rect.x0, rect.y0),
        Point::new(rect.x1, rect.y0),
        Point::new(rect.x1, rect.y1),
        Point::new(rect.x0, rect.y1),
    ];
    (0..4).any(|i| {
        !segment
            .path
            .intersect_line(Line::new(corners[i], corners[(i + 1) % 4]))
            .is_empty()
    })
}

fn side_offset(bounds: Rect, preferred: Point, anchor: Point, dx: f64, dy: f64) -> Vec2 {
    let normal = if bounds.width() >= bounds.height() {
        Vec2::new(0.0, dy)
    } else {
        Vec2::new(dx, 0.0)
    };
    if (preferred - anchor).dot(normal) < 0.0 {
        -normal
    } else {
        normal
    }
}

pub(super) fn prepare_shaft(
    route: &CanonicalPaintedEdge,
    segments: &[PathSeg],
    rough: Option<&BezPath>,
    markers: &[Option<DiagramBounds>; 2],
    work: &mut OperationLayoutWorkControl,
) -> Result<PaintedShaft> {
    let capacity = rough.map_or(segments.len(), |path| path.elements().len());
    work.charge_adapter(capacity)?;
    let mut indexed = work.try_vec_with_capacity(capacity)?;
    if let Some(rough) = rough {
        indexed.extend(rough.segments().map(ShaftSegment::new));
    } else {
        indexed.extend(segments.iter().copied().map(ShaftSegment::new));
    }
    let bounds = &route.path.bounds;
    Ok(PaintedShaft {
        bounds: Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y),
        segments: indexed,
        markers: markers.each_ref().map(|marker| {
            marker
                .as_ref()
                .map(|marker| Rect::new(marker.min_x, marker.min_y, marker.max_x, marker.max_y))
        }),
    })
}

pub(super) struct ShaftIndex<'a> {
    shafts: &'a [PaintedShaft],
    index: Bvh<usize>,
    stroke_outset: f64,
}

impl<'a> ShaftIndex<'a> {
    pub(super) fn new(
        shafts: &'a [PaintedShaft],
        stroke_outset: f64,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Self> {
        work.charge_adapter(shafts.len())?;
        let mut indices = Vec::new();
        indices
            .try_reserve_exact(shafts.len())
            .map_err(|_| work.map_shoal_error(merman_layout_shoal::LayoutError::AllocationLimit))?;
        indices.extend(0..shafts.len());
        let index = build_index(
            indices,
            |&edge| {
                let shaft = &shafts[edge];
                shaft
                    .markers
                    .iter()
                    .flatten()
                    .copied()
                    .fold(shaft.bounds, |bounds, marker| bounds.union(marker))
            },
            work,
        )?;
        Ok(Self {
            shafts,
            index,
            stroke_outset,
        })
    }

    /// One visit per painted shaft, even when it crosses more than one candidate.
    pub(super) fn title_position(
        &self,
        candidates: [Rect; 3],
        work: &mut OperationLayoutWorkControl,
    ) -> Result<(f64, bool)> {
        let guards = candidates.map(|area| area.inflate(self.stroke_outset, self.stroke_outset));
        let region = guards[0].union(guards[1]).union(guards[2]);
        let mut counts = [0usize; 3];
        let _ = self.index.visit(|entry| -> Result<_> {
            work.charge_adapter(1)?;
            let shaft = match entry {
                BvhEntry::Node(bounds) => return Ok(Continue(rects_touch(region, rect(bounds)))),
                BvhEntry::Item(&edge) => &self.shafts[edge],
            };
            let mut hits = candidates.map(|area| {
                shaft
                    .markers
                    .iter()
                    .flatten()
                    .any(|&marker| area.intersect(marker).area() > 0.0)
            });
            if rects_touch(region, shaft.bounds) {
                work.charge_adapter(shaft.segments.len())?;
                for segment in &shaft.segments {
                    for (hit, guard) in hits.iter_mut().zip(guards) {
                        *hit |= !*hit && shaft_intersects(segment, guard);
                    }
                    if hits == [true; 3] {
                        break;
                    }
                }
            }
            for (count, hit) in counts.iter_mut().zip(hits) {
                *count += usize::from(hit);
            }
            Ok(Continue(true))
        })?;
        let (best, hits) = counts
            .into_iter()
            .enumerate()
            .min_by_key(|&(_, n)| n)
            .unwrap();
        Ok((candidates[best].center().x, hits > 0))
    }

    fn blocks(
        &self,
        region: Rect,
        ink: Rect,
        owner: Option<usize>,
        work: &mut OperationLayoutWorkControl,
        mut blocks: impl FnMut(&ShaftSegment, &mut OperationLayoutWorkControl) -> Result<bool>,
    ) -> Result<bool> {
        Ok(self
            .index
            .visit(|entry| -> Result<_> {
                work.charge_adapter(1)?;
                let edge = match entry {
                    BvhEntry::Node(bounds) => {
                        return Ok(Continue(rects_touch(region, rect(bounds))));
                    }
                    BvhEntry::Item(&edge) => edge,
                };
                let shaft = &self.shafts[edge];
                // The owner's shaft may be clipped. Its endpoint markers must stay visible.
                if shaft
                    .markers
                    .iter()
                    .flatten()
                    .any(|&marker| ink.intersect(marker).area() > 0.0)
                {
                    return Ok(Break(()));
                }
                if Some(edge) != owner && rects_touch(region, shaft.bounds) {
                    for segment in &shaft.segments {
                        work.charge_adapter(1)?;
                        if rects_touch(region, segment.bounds) && blocks(segment, work)? {
                            return Ok(Break(()));
                        }
                    }
                }
                Ok(Continue(true))
            })?
            .is_break())
    }

    fn host_distance(
        &self,
        edge: usize,
        center: Point,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<f64> {
        let segments = &self.shafts[edge].segments;
        work.charge_adapter(segments.len())?;
        Ok(segments
            .iter()
            .map(|segment| segment.path.nearest(center, 1e-3).distance_sq)
            .fold(f64::INFINITY, f64::min)
            .sqrt())
    }

    fn nearest_run(
        &self,
        edge: usize,
        at: Point,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<(&ShaftSegment, Point)>> {
        let segments = &self.shafts[edge].segments;
        work.charge_adapter(segments.len())?;
        Ok(segments
            .iter()
            .map(|segment| (segment, segment.path.nearest(at, 1e-3)))
            .min_by(|(_, a), (_, b)| a.distance_sq.total_cmp(&b.distance_sq))
            .map(|(segment, near)| (segment, segment.path.eval(near.t))))
    }

    fn blocks_caption(
        &self,
        edge: usize,
        caption: Rect,
        anchor_distance: Option<f64>,
        max_distance: Option<f64>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let center = caption.center();
        let guard = caption.inflate(self.stroke_outset, self.stroke_outset);
        if max_distance.is_some_and(|limit| {
            !self.shafts[edge]
                .bounds
                .inflate(limit, limit)
                .contains(center)
        }) {
            return Ok(true);
        }
        let mut exact = anchor_distance.is_none();
        let distance = match anchor_distance {
            Some(distance) => distance,
            None => self.host_distance(edge, center, work)?,
        };
        if max_distance.is_some_and(|limit| distance > limit) {
            return Ok(true);
        }
        let mut reach = distance + OWNERSHIP_CLEARANCE;
        if !reach.is_finite() {
            return Ok(true);
        }
        let region = guard.union(Rect::from_center_size(center, (2.0 * reach, 2.0 * reach)));
        self.blocks(region, caption, Some(edge), work, |segment, work| {
            if shaft_intersects(segment, guard) {
                return Ok(true);
            }
            let vicinity = Rect::from_center_size(center, (2.0 * reach, 2.0 * reach));
            if !rects_touch(vicinity, segment.bounds) {
                return Ok(false);
            }
            let distance = segment.path.nearest(center, 1e-3).distance_sq;
            if distance > reach * reach {
                return Ok(false);
            }
            // The probe's anchor bounds the owner distance. Measure the exact minimum only
            // when a rival could otherwise reject this seat.
            if !exact {
                reach = self.host_distance(edge, center, work)? + OWNERSHIP_CLEARANCE;
                exact = true;
            }
            Ok(distance <= reach * reach)
        })
    }
}

pub(super) fn reseat(
    routes: &mut [super::PaintedRelation],
    shafts: &ShaftIndex<'_>,
    obstacles: Vec<Rect>,
    (horizontal, scene_height): (Option<[f64; 2]>, f64),
    profile: CardGridGeometryProfile,
    work: &mut OperationLayoutWorkControl,
) -> Result<bool> {
    let hard = build_index(obstacles, |rect| *rect, work)?;
    work.charge_adapter(routes.len())?;
    let compact = profile != CardGridGeometryProfile::Classic;
    let mut placed = BoundsIndex::default();
    let mut seat = |edge: usize,
                    route: &mut super::PaintedRelation,
                    recover: bool,
                    work: &mut OperationLayoutWorkControl|
     -> Result<bool> {
        if let Some(label) = route.label.as_mut() {
            if compact && label.ink.height() > scene_height {
                route.seated = false;
                return Ok(false);
            }
            let scene = SeatScene {
                hard: &hard,
                placed: &placed,
                shafts,
                horizontal,
            };
            if !recover || compact {
                route.seated = scene.preferred_seat(edge, label, route.seated, compact, work)?;
            }
            if recover
                && !route.seated
                && let Some(shift) = scene.find_seat(
                    edge,
                    label.ink,
                    compact.then_some(label.preferred_offset),
                    work,
                )?
            {
                label.translate(shift);
                route.seated = true;
            }
            if route.seated {
                placed
                    .insert(bounds(label.ink), work)
                    .map_err(|error| work.map_shoal_error(error))?;
            }
        }
        Ok(route.label.is_none() || route.seated)
    };
    if !compact {
        // Keep the grid seats in relation order before filling the remaining seats.
        let mut needs_seat = false;
        for (edge, route) in routes.iter_mut().enumerate() {
            needs_seat |= !seat(edge, route, false, work)?;
        }
        if !needs_seat {
            return Ok(false);
        }
        let mut exterior = false;
        for (edge, route) in routes.iter_mut().enumerate() {
            work.charge_adapter(1)?;
            if !route.seated {
                exterior |= !seat(edge, route, true, work)?;
            }
        }
        return Ok(exterior);
    }

    let mut order = work.try_vec_with_capacity(routes.len())?;
    for (edge, route) in routes.iter().enumerate() {
        if let Some(label) = &route.label {
            let span = shafts.shafts[edge].bounds;
            let room = (span.width() / label.ink.width().max(1.0))
                .max(span.height() / label.ink.height().max(1.0));
            order.push((room, edge));
        }
    }
    // Short relationships have fewer alternatives if another caption occupies the only
    // usable pocket along their shaft. Seat them ahead of routes with room to slide.
    let passes = order.len().checked_ilog2().map_or(0, |n| n as usize + 1);
    work.charge_adapter(work.checked_mul(order.len(), passes)?)?;
    order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));

    let mut exterior = false;
    for (_, edge) in order {
        work.charge_adapter(1)?;
        exterior |= !seat(edge, &mut routes[edge], true, work)?;
    }
    Ok(exterior)
}

/// Keep unseated captions outside all painted shafts and already placed captions. Their
/// visible endpoint reference and original relation ID identify the host at this distance.
pub(super) fn place_exterior(
    routes: &mut [super::PaintedRelation],
    relations: &[C4RelLayout],
    diagram: &DiagramBounds,
    horizontal: Option<[f64; 2]>,
    (typography, conf, measurer): (
        &merman_render_graph::c4::C4TypographyThemePlan,
        &merman_render_graph::c4::C4LayoutSettings,
        &dyn crate::text::TextMeasurer,
    ),
    work: &mut OperationLayoutWorkControl,
) -> Result<()> {
    work.charge_adapter(work.checked_mul(routes.len(), 2)?)?;
    let max_width = horizontal.map(|[left, right]| right - left);
    let reference_cutout = |reference: &mut C4RelLayout,
                            work: &mut OperationLayoutWorkControl|
     -> Result<Option<Rect>> {
        work.with_direct_meter(|meter| {
            let measure = C4Measurement {
                typography,
                conf,
                measurer,
                work: meter,
            };
            Ok(measure_c4_relation_label(reference, &measure, true)?.map(|(cutout, _)| cutout))
        })
    };
    let mut bottom = diagram.max_y;
    for route in routes.iter().filter(|route| route.seated) {
        if let Some(label) = &route.label {
            bottom = bottom.max(label.ink.y1);
        }
    }
    for (index, (route, relation)) in routes.iter_mut().zip(relations).enumerate() {
        let Some(label) = route.label.as_mut().filter(|_| !route.seated) else {
            continue;
        };
        let arrow = match c4_relation_markers(&relation.rel_type) {
            (true, true) => "↔",
            (true, false) => "←",
            (false, true) => "→",
            (false, false) => "—",
        };
        work.charge_adapter(work.checked_add(relation.from.len(), relation.to.len())?)?;
        let mut reference = relation.clone();
        reference.techn = None;
        reference.label.text = format!("{} {arrow} {} ({})", relation.from, relation.to, index + 1);
        reference.label.line_count = split_mermaid_common_br_lines(&reference.label.text).len();
        let mut cutout = reference_cutout(&mut reference, work)?;
        if let Some(width) = max_width
            && cutout
                .is_some_and(|cutout| typography.routed_caption_footprint(cutout).width() > width)
        {
            reference.label.text = work.with_direct_meter(|meter| {
                let measure = C4Measurement {
                    typography,
                    conf,
                    measurer,
                    work: meter,
                };
                measure.wrap_routed_reference(&reference.label.text, width)
            })?;
            reference.label.line_count = split_mermaid_common_br_lines(&reference.label.text).len();
            cutout = reference_cutout(&mut reference, work)?;
        }
        if let Some(cutout) = cutout {
            let ink = typography.routed_caption_footprint(cutout);
            let y = label.ink.y0 - SHAFT_CLEARANCE - ink.y1;
            let shift = Vec2::new(label.origin.x, y);
            reference.label.y = y - label.origin.y;
            label.ink = label.ink.union(ink + shift);
            label.cutout = label.cutout.union(cutout + shift);
            label.reference = Some(Box::new(reference.label));
        }
        let x = horizontal.map_or(diagram.min_x, |[left, right]| {
            diagram
                .min_x
                .clamp(left, (right - label.ink.width()).max(left))
        });
        label.translate(Vec2::new(
            x - label.ink.x0,
            bottom + SHAFT_CLEARANCE - label.ink.y0,
        ));
        bottom = label.ink.y1;
        route.seated = true;
    }
    Ok(())
}

fn build_index<T>(
    items: Vec<T>,
    extent: impl Fn(&T) -> Rect,
    work: &mut OperationLayoutWorkControl,
) -> Result<Bvh<T>> {
    Bvh::build_controlled(items, |item| bounds(extent(item)), work)
        .map_err(|error| work.map_shoal_error(error))
}

struct SeatScene<'a> {
    hard: &'a Bvh<Rect>,
    placed: &'a BoundsIndex,
    shafts: &'a ShaftIndex<'a>,
    horizontal: Option<[f64; 2]>,
}

impl SeatScene<'_> {
    fn preferred_seat(
        &self,
        edge: usize,
        label: &mut PlacedRelationLabel,
        seated: bool,
        compact: bool,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        let offset = label.preferred_offset;
        if offset != Vec2::ZERO {
            // An authored shift can move a caption that already sits beside its shaft.
            work.charge_adapter(1)?;
            let clearance = self.shafts.stroke_outset + SHAFT_CLEARANCE;
            let reach = label.ink.width().hypot(label.ink.height()) + clearance;
            let candidate = label.ink + offset;
            if candidate.is_finite() && self.can_seat(edge, candidate, Some(reach), work)? {
                label.translate(offset);
                return Ok(true);
            }
        }
        if compact
            && seated
            && self.horizontal.is_some()
            && let Some(shift) = self.fitted_inline_shift(edge, label.ink, work)?
        {
            label.translate(shift);
            return Ok(true);
        }
        Ok(seated && self.can_seat(edge, label.ink, None, work)?)
    }

    fn can_seat(
        &self,
        edge: usize,
        ink: Rect,
        max_distance: Option<f64>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<bool> {
        Ok(self
            .horizontal
            .is_none_or(|[left, right]| left <= ink.x0 && ink.x1 <= right)
            && hard_overlap(self.hard, ink, work)?.is_none()
            && !self
                .placed
                .any_overlap(bounds(ink), work)
                .map_err(|error| work.map_shoal_error(error))?
            && !self
                .shafts
                .blocks_caption(edge, ink, None, max_distance, work)?)
    }

    fn fitted_inline_shift(
        &self,
        edge: usize,
        ink: Rect,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<Vec2>> {
        // On a folded vertical run, use the shaft's column when it has a clear cutout.
        // Keeping the existing row avoids moving the text away from the kernel's seat.
        let center = ink.center();
        if let Some((segment, anchor)) = self.shafts.nearest_run(edge, center, work)?
            && segment.bounds.height() > segment.bounds.width()
        {
            let shift = Vec2::new(anchor.x - center.x, 0.0);
            if shift.x.abs() >= ink.width() / 2.0 && self.can_seat(edge, ink + shift, None, work)? {
                return Ok(Some(shift));
            }
        }
        Ok(None)
    }

    fn find_seat(
        &self,
        edge: usize,
        ink: Rect,
        preferred_offset: Option<Vec2>,
        work: &mut OperationLayoutWorkControl,
    ) -> Result<Option<Vec2>> {
        let segments = &self.shafts.shafts[edge].segments;
        let center = ink.center();
        let preferred = center
            + preferred_offset
                .filter(|offset| offset.hypot() <= ink.width().hypot(ink.height()))
                .unwrap_or(Vec2::ZERO);
        let clearance = self.shafts.stroke_outset + SHAFT_CLEARANCE;
        let dx = ink.width() / 2.0 + clearance;
        let dy = ink.height() / 2.0 + clearance;
        let x_range = self
            .horizontal
            .map(|[left, right]| [left - ink.x0, right - ink.x1]);
        if x_range.is_some_and(|[lo, hi]| lo > hi) {
            return Ok(None);
        }
        let mut blocker: Option<Rect> = None;
        let mut probe = |anchor: Point, offset: Vec2, work: &mut OperationLayoutWorkControl| {
            work.charge_adapter(1)?;
            let mut shift = anchor + offset - center;
            let host_distance = if let Some([lo, hi]) = x_range {
                shift.x = shift.x.clamp(lo, hi);
                (center + shift - anchor).hypot()
            } else {
                offset.hypot()
            };
            let caption = ink + shift;
            if !shift.is_finite()
                || blocker.is_some_and(|rect| caption.intersect(rect).area() > 0.0)
            {
                return Ok(None);
            }
            blocker = hard_overlap(self.hard, caption, work)?;
            if blocker.is_some() {
                return Ok(None);
            }
            if self
                .placed
                .any_overlap(bounds(caption), work)
                .map_err(|error| work.map_shoal_error(error))?
                || self
                    .shafts
                    .blocks_caption(edge, caption, Some(host_distance), None, work)?
            {
                return Ok(None);
            }
            Ok::<_, crate::Error>(Some(shift))
        };

        // Most marginal seats can stay on their original run. Probe it before sweeping
        // the whole relationship, and stop as soon as a caption is clear of its peers.
        if let Some((segment, anchor)) = self.shafts.nearest_run(edge, preferred, work)? {
            let shoulder = side_offset(segment.bounds, preferred, anchor, dx, dy) / 2.0;
            for offset in [shoulder, Vec2::ZERO, -shoulder] {
                if let Some(shift) = probe(anchor, offset, work)? {
                    return Ok(Some(shift));
                }
            }
        }

        // Search on and just off each run before trying positions beside the shaft.
        for scale in [0.5, 1.0] {
            work.charge_adapter(segments.len())?;
            for segment in segments {
                let along = segment.bounds.size();
                let (run, half_with_clearance) = if along.width >= along.height {
                    (along.width, dx)
                } else {
                    (along.height, dy)
                };
                let inset = (half_with_clearance / run).min(0.5);
                let near = segment.path.nearest(preferred, 1e-3).t;
                let stops = [
                    near.clamp(inset, 1.0 - inset),
                    0.5,
                    inset,
                    1.0 - inset,
                    0.0,
                    1.0,
                ];
                for (index, &t) in stops.iter().enumerate() {
                    if stops[..index].contains(&t) {
                        continue;
                    }
                    let anchor = segment.path.eval(t);
                    let side = scale * side_offset(segment.bounds, preferred, anchor, dx, dy);
                    let offsets = [side, -side, Vec2::ZERO];
                    let offsets = if scale == 0.5 {
                        &offsets[..]
                    } else {
                        &offsets[..2]
                    };
                    for &offset in offsets {
                        if let Some(shift) = probe(anchor, offset, work)? {
                            return Ok(Some(shift));
                        }
                    }
                }
                if scale == 0.5 && x_range.is_some() {
                    let inline_inset = ((half_with_clearance - SHAFT_CLEARANCE) / run).min(0.5);
                    for t in [inline_inset, 1.0 - inline_inset] {
                        if !stops.contains(&t)
                            && let Some(shift) = probe(segment.path.eval(t), Vec2::ZERO, work)?
                        {
                            return Ok(Some(shift));
                        }
                    }
                }
            }
        }
        // A tight bend can leave a clear pocket diagonally beyond its elbow, even when
        // every perpendicular probe is blocked. Restrict those probes to the run ends.
        work.charge_adapter(segments.len())?;
        for segment in segments {
            for anchor in [segment.path.start(), segment.path.end()] {
                for offset in [-dx, dx]
                    .into_iter()
                    .flat_map(|x| [-dy, dy].map(|y| Vec2::new(x, y)))
                {
                    if let Some(shift) = probe(anchor, offset, work)? {
                        return Ok(Some(shift));
                    }
                }
            }
        }
        if preferred_offset.is_none() {
            return Ok(None);
        }
        // The room beside a short run can be divided by a through shaft. Try the open
        // side of the terminal card, where the caption can still be nearest this run.
        let mut terminals = [(segments.first(), true), (segments.last(), false)];
        let distance = |(segment, start): (Option<&ShaftSegment>, bool)| {
            segment.map_or(f64::INFINITY, |segment| {
                let anchor = if start {
                    segment.path.start()
                } else {
                    segment.path.end()
                };
                (preferred - anchor).hypot2()
            })
        };
        if distance(terminals[1]) < distance(terminals[0]) {
            terminals.swap(0, 1);
        }
        for (segment, start) in terminals {
            let Some(segment) = segment else { continue };
            let [anchor, peer] = if start {
                [segment.path.start(), segment.path.end()]
            } else {
                [segment.path.end(), segment.path.start()]
            };
            let (along, across) = if segment.bounds.width() >= segment.bounds.height() {
                (
                    Vec2::new(dx / 4.0 * (anchor.x - peer.x).signum(), 0.0),
                    Vec2::new(0.0, dy),
                )
            } else {
                (
                    Vec2::new(0.0, dy / 4.0 * (anchor.y - peer.y).signum()),
                    Vec2::new(dx, 0.0),
                )
            };
            for direction in [-1.0, 1.0] {
                work.charge_adapter(1)?;
                let mut offset = along + direction * across;
                let at = ink + (anchor + offset - center);
                if let Some(obstacle) = hard_overlap(self.hard, at, work)? {
                    let distance = if across.x == 0.0 {
                        if direction < 0.0 {
                            at.y1 - obstacle.y0
                        } else {
                            obstacle.y1 - at.y0
                        }
                    } else if direction < 0.0 {
                        at.x1 - obstacle.x0
                    } else {
                        obstacle.x1 - at.x0
                    };
                    let reach = across.x + across.y;
                    if distance > 2.0 * reach {
                        continue;
                    }
                    offset += direction * (distance + SHAFT_CLEARANCE) / reach * across;
                }
                if let Some(shift) = probe(anchor, offset, work)? {
                    return Ok(Some(shift));
                }
            }
        }
        Ok(None)
    }
}

fn hard_overlap(
    hard: &Bvh<Rect>,
    caption: Rect,
    work: &mut OperationLayoutWorkControl,
) -> Result<Option<Rect>> {
    let mut blocker = None;
    let _ = hard.visit(|entry| -> Result<_> {
        work.charge_adapter(1)?;
        Ok(match entry {
            BvhEntry::Node(bounds) => Continue(rects_touch(caption, rect(bounds))),
            BvhEntry::Item(&obstacle) if caption.intersect(obstacle).area() > 0.0 => {
                blocker = Some(obstacle);
                Break(())
            }
            BvhEntry::Item(_) => Continue(true),
        })
    })?;
    Ok(blocker)
}

fn rect(bounds: Bounds) -> Rect {
    Rect::new(bounds.x[0], bounds.y[0], bounds.x[1], bounds.y[1])
}

fn bounds(rect: Rect) -> Bounds {
    Bounds {
        x: [rect.x0, rect.x1],
        y: [rect.y0, rect.y1],
    }
}

fn rects_touch(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph_layout::route_paint::PaintedRoute;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
    use kurbo::Shape;
    use std::sync::Arc;

    #[test]
    fn c4_cutout_checks_curve_geometry_and_axis_contact() {
        let elbow = ShaftSegment::new(PathSeg::Quad(kurbo::QuadBez::new(
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
        )));
        assert!(!shaft_intersects(&elbow, Rect::new(0.0, 8.0, 2.0, 10.0)));
        assert!(shaft_intersects(&elbow, Rect::new(6.0, 2.0, 9.0, 3.0)));
        let line = ShaftSegment::new(PathSeg::Line(Line::new((-5.0, 0.0), (5.0, 0.0))));
        assert!(shaft_intersects(&line, Rect::new(-2.0, 0.0, 2.0, 1.0)));
    }

    fn constrained_work() -> OperationLayoutWorkControl {
        OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::constrained(),
        )))
    }

    fn horizontal_shaft(y: f64) -> PaintedShaft {
        let segment = ShaftSegment::new(PathSeg::Line(Line::new((0.0, y), (10.0, y))));
        PaintedShaft {
            bounds: segment.bounds,
            segments: vec![segment],
            markers: [None; 2],
        }
    }

    #[test]
    fn c4_title_selection_counts_bending_shafts_and_marker_ink() {
        let shaft = |d: &str, marker| {
            let path = BezPath::from_svg(d).unwrap();
            PaintedShaft {
                bounds: path.bounding_box(),
                segments: path.segments().map(ShaftSegment::new).collect(),
                markers: [None, marker],
            }
        };
        let mut work = constrained_work();
        // Both shafts enter above the title band. The second one turns across the middle
        // inside the band, so sampling only its top contact would miss the intersection.
        let paths = [
            shaft("M5,-10 L5,30", None),
            shaft("M16,-10 L16,13 L27,13 L27,30", None),
            shaft("M32,-10 L32,6", Some(Rect::new(31.0, 6.0, 35.0, 11.0))),
        ];
        let candidates = [
            Rect::new(20.0, 10.0, 30.0, 15.0),
            Rect::new(0.0, 10.0, 10.0, 15.0),
            Rect::new(32.0, 10.0, 42.0, 15.0),
        ];
        for (shafts, expected) in [
            (&paths[..2], (37.0, false)),
            (&paths[1..], (5.0, false)),
            (&paths[..], (25.0, true)),
        ] {
            let index = ShaftIndex::new(shafts, 0.5, &mut work).unwrap();
            assert_eq!(
                index.title_position(candidates, &mut work).unwrap(),
                expected
            );
        }
    }

    fn initial_caption(ink: Rect) -> super::super::PaintedRelation {
        super::super::PaintedRelation {
            shaft: CanonicalPaintedEdge {
                path: PaintedRoute {
                    d: "M0,0L10,0".into(),
                    bounds: DiagramBounds {
                        min_x: 0.0,
                        min_y: 0.0,
                        max_x: 10.0,
                        max_y: 0.0,
                    },
                },
                marker_points: std::array::from_fn(|_| LayoutPoint { x: 0.0, y: 0.0 }),
                data_points: Vec::new(),
                markers: Default::default(),
            },
            rough_centerline: None,
            label: Some(PlacedRelationLabel {
                origin: LayoutPoint { x: 0.0, y: 0.0 },
                ink,
                cutout: ink,
                reference: None,
                preferred_offset: Vec2::ZERO,
            }),
            seated: true,
        }
    }

    #[test]
    fn c4_shaft_index_obeys_work_budget() {
        let paths = [horizontal_shaft(0.0), horizontal_shaft(10.0)];
        let mut policy = RenderResourcePolicy::constrained();
        policy
            .apply_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        let mut limited =
            OperationLayoutWorkControl::new(Arc::new(OperationWorkMeter::new(policy)));
        assert!(ShaftIndex::new(&paths, 0.5, &mut limited).is_err());
    }

    #[test]
    fn c4_initial_caption_nearer_a_foreign_shaft_is_reseated() {
        let paths = [horizontal_shaft(0.0), horizontal_shaft(9.0)];
        let mut work = constrained_work();
        let shafts = ShaftIndex::new(&paths, 0.5, &mut work).unwrap();
        let ink = Rect::new(2.0, 4.0, 6.0, 6.0);
        let mut routes = [initial_caption(ink)];
        assert!(
            !reseat(
                &mut routes,
                &shafts,
                Vec::new(),
                (None, f64::INFINITY),
                CardGridGeometryProfile::Native,
                &mut work
            )
            .unwrap()
        );
        let caption = routes[0].label.as_ref().unwrap().ink;
        assert_ne!(caption, ink);
        assert!(
            !shafts
                .blocks_caption(0, caption, None, None, &mut work)
                .unwrap()
        );
    }

    #[test]
    fn c4_natural_initial_captions_cannot_overlap() {
        let paths = [horizontal_shaft(0.0), horizontal_shaft(12.0)];
        let mut work = constrained_work();
        let shafts = ShaftIndex::new(&paths, 0.5, &mut work).unwrap();
        let first = Rect::new(2.0, -3.0, 6.0, 7.0);
        let second = Rect::new(2.0, 5.0, 6.0, 15.0);
        assert!(
            !shafts
                .blocks_caption(0, first, None, None, &mut work)
                .unwrap()
        );
        assert!(
            !shafts
                .blocks_caption(1, second, None, None, &mut work)
                .unwrap()
        );
        let mut routes = [initial_caption(first), initial_caption(second)];

        assert!(
            !reseat(
                &mut routes,
                &shafts,
                Vec::new(),
                (None, f64::INFINITY),
                CardGridGeometryProfile::Native,
                &mut work
            )
            .unwrap()
        );
        let [first, second] = routes.map(|route| route.label.unwrap().ink);
        assert_eq!(first.intersect(second).area(), 0.0);
        assert!(
            !shafts
                .blocks_caption(1, second, None, None, &mut work)
                .unwrap()
        );
    }

    #[test]
    fn c4_initial_seat_blocked_by_a_hard_obstacle_moves_or_uses_exterior() {
        let paths = [horizontal_shaft(0.0)];
        let mut work = constrained_work();
        let shafts = ShaftIndex::new(&paths, 0.5, &mut work).unwrap();
        let ink = Rect::new(3.0, -1.0, 7.0, 1.0);
        let obstacle = Rect::new(2.0, -4.0, 9.0, 4.0);
        let mut routes = [initial_caption(ink)];
        assert!(
            !reseat(
                &mut routes,
                &shafts,
                vec![obstacle],
                (None, f64::INFINITY),
                CardGridGeometryProfile::Native,
                &mut work
            )
            .unwrap()
        );
        let caption = routes[0].label.as_ref().unwrap().ink;
        assert_eq!(caption.intersect(obstacle).area(), 0.0);

        let wall = Rect::new(-30.0, -10.0, 40.0, 10.0);
        let mut routes = [initial_caption(ink)];
        assert!(
            reseat(
                &mut routes,
                &shafts,
                vec![wall],
                (None, f64::INFINITY),
                CardGridGeometryProfile::Native,
                &mut work
            )
            .unwrap()
        );
        assert!(!routes[0].seated);
    }

    #[test]
    fn c4_initial_caption_cannot_cover_its_own_marker() {
        let marker = Rect::new(4.0, -3.0, 9.0, 3.0);
        let mut path = horizontal_shaft(0.0);
        path.markers[1] = Some(marker);
        let paths = [path];
        let mut work = constrained_work();
        let shafts = ShaftIndex::new(&paths, 0.5, &mut work).unwrap();
        let mut routes = [initial_caption(Rect::new(3.0, -1.0, 7.0, 1.0))];
        assert!(
            !reseat(
                &mut routes,
                &shafts,
                Vec::new(),
                (None, f64::INFINITY),
                CardGridGeometryProfile::Native,
                &mut work
            )
            .unwrap()
        );
        let caption = routes[0].label.as_ref().unwrap();
        assert_eq!(caption.ink.intersect(marker).area(), 0.0);
    }

    #[test]
    fn c4_reseating_requires_clearance_from_both_obstacles_and_captions() {
        let mut work = constrained_work();
        let paths = [horizontal_shaft(0.0), horizontal_shaft(-4.5)];
        let shafts = ShaftIndex::new(&paths, 0.5, &mut work).unwrap();
        let obstacle = Rect::new(-30.0, -20.0, 30.0, 0.5);
        let hard = build_index(vec![obstacle], |rect| *rect, &mut work).unwrap();
        let peer = Rect::new(-30.0, 0.5, 30.0, 4.0);
        let mut placed = BoundsIndex::default();
        placed.insert(bounds(peer), &mut work).unwrap();
        let scene = SeatScene {
            hard: &hard,
            placed: &placed,
            shafts: &shafts,
            horizontal: None,
        };
        let ink = Rect::new(3.0, -1.0, 7.0, 1.0);
        assert!(
            scene
                .find_seat(0, ink, Some(Vec2::ZERO), &mut work)
                .unwrap()
                .is_none()
        );

        let bounded = SeatScene {
            horizontal: Some([0.0, 10.0]),
            ..scene
        };
        assert!(
            bounded
                .find_seat(0, ink, Some(Vec2::ZERO), &mut work)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn c4_caption_can_use_the_clear_pocket_beyond_a_terminal_card() {
        let shaft = |a, b| {
            let segment = ShaftSegment::new(PathSeg::Line(Line::new(a, b)));
            PaintedShaft {
                bounds: segment.bounds,
                segments: vec![segment],
                markers: [None; 2],
            }
        };
        let paths = [
            shaft((0.0, 0.0), (160.0, 0.0)),
            shaft((74.0, -150.0), (74.0, 150.0)),
            shaft((-107.0, -150.0), (-107.0, 150.0)),
            shaft((245.0, -150.0), (245.0, 150.0)),
        ];
        let mut work = constrained_work();
        let shafts = ShaftIndex::new(&paths, 0.5, &mut work).unwrap();
        let cards = vec![
            Rect::new(-216.0, -43.0, 0.0, 43.0),
            Rect::new(160.0, -43.0, 376.0, 43.0),
        ];
        let mut routes = [initial_caption(Rect::new(20.0, -27.5, 140.0, 27.5))];

        assert!(
            !reseat(
                &mut routes,
                &shafts,
                cards,
                (None, f64::INFINITY),
                CardGridGeometryProfile::Native,
                &mut work
            )
            .unwrap()
        );
        let ink = routes[0].label.as_ref().unwrap().ink;
        assert!(ink.y0 >= 43.0 || ink.y1 <= -43.0);
        assert!(
            !shafts
                .blocks_caption(0, ink, None, None, &mut work)
                .unwrap()
        );
    }
}
