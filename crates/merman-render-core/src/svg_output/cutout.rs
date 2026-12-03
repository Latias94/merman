//! Rectangular cutouts in the coordinate space of an SVG shaft.

use std::fmt;

use kurbo::{BezPath, Line, ParamCurve, PathSeg, Point, Rect, Shape, Vec2};

use crate::{
    Error, Result,
    number_format::{canonical_number as fmt_number, canonicalize_number},
    resources::OperationWorkMeter,
    svg_output::SvgOutput,
    xml::escape_attr_display,
};

/// Tests a resolved label paint without assuming a backdrop for unresolved CSS values.
pub fn is_transparent_paint(paint: &str) -> bool {
    let paint = paint.trim();
    paint.eq_ignore_ascii_case("none")
        || paint.eq_ignore_ascii_case("transparent")
        || merman_model::css_color::parse(paint).is_some_and(|color| color.rgba.alpha == 0.0)
}

/// Measured text window for a container title, including clearance in either orientation.
#[doc(hidden)]
pub fn title_footprint(label: &crate::LayoutLabel) -> Option<Rect> {
    if label.width <= 0.0 || label.height <= 0.0 {
        return None;
    }
    let measured = Rect::from_center_size((label.x, label.y), (label.width, label.height));
    let footprint = measured.inflate(2.0, 2.0);
    (valid_hole(&measured) && valid_hole(&footprint)).then_some(footprint)
}

/// Caption envelopes indexed in a common coordinate space for a shaft paint pass.
#[derive(Default)]
pub struct CaptionCutouts(Vec<Caption>);

struct Caption {
    bounds: Rect,
    subtree: Rect,
}

impl CaptionCutouts {
    pub fn new(holes: impl IntoIterator<Item = Rect>, work: &OperationWorkMeter) -> Result<Self> {
        let mut entries = Vec::new();
        for bounds in holes {
            work.charge_emit_work(1)?;
            if valid_hole(&bounds) {
                entries.push(Caption {
                    bounds,
                    subtree: bounds,
                });
            }
        }
        Self::partition(&mut entries, work)?;
        Ok(Self(entries))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    // Store the bounding-volume tree in median order, splitting on the longer axis.
    fn partition(entries: &mut [Caption], work: &OperationWorkMeter) -> Result<()> {
        if entries.len() < 2 {
            return Ok(());
        }
        work.charge_emit_work(entries.len())?;
        let region = entries
            .iter()
            .map(|caption| caption.bounds)
            .reduce(|a, b| a.union(b))
            .expect("nonempty captions");
        let center = |caption: &Caption| {
            let center = caption.bounds.center();
            if region.width() >= region.height() {
                center.x
            } else {
                center.y
            }
        };
        let (left, median, right) = entries
            .select_nth_unstable_by(entries.len() / 2, |a, b| center(a).total_cmp(&center(b)));
        median.subtree = region;
        Self::partition(left, work)?;
        Self::partition(right, work)
    }

    fn query(
        entries: &[Caption],
        base: usize,
        region: Rect,
        work: &OperationWorkMeter,
        visit: &mut impl FnMut(usize, Rect),
    ) -> Result<()> {
        let mid = entries.len() / 2;
        let Some(entry) = entries.get(mid) else {
            return Ok(());
        };
        if !touches(region, entry.subtree) {
            return Ok(());
        }
        // Every admitted node visits at most two children, including pruned subtrees.
        work.charge_emit_work(1)?;
        if touches(region, entry.bounds) {
            visit(base + mid, entry.bounds);
        }
        Self::query(&entries[..mid], base, region, work, visit)?;
        Self::query(&entries[mid + 1..], base + mid + 1, region, work, visit)
    }

    /// Returns holes in the shaft's own space. `origin` maps that space into the index.
    pub fn shaft_holes(
        &self,
        d: &str,
        shaft_bounds: Rect,
        stroke_outset: f64,
        origin: Vec2,
        work: &OperationWorkMeter,
    ) -> Result<Vec<Rect>> {
        self.filter_shaft_holes(shaft_bounds, stroke_outset, origin, work, &mut |holes| {
            work.charge_emit_work(d.len().div_ceil(16))?;
            if let Ok(shaft) = BezPath::from_svg(d) {
                work.charge_emit_work(holes.len().saturating_mul(shaft.elements().len()))?;
                holes.retain(|hole| path_intersects_rect(&shaft, *hole, stroke_outset));
            }
            Ok(())
        })
    }

    #[doc(hidden)]
    pub fn filter_shaft_holes(
        &self,
        shaft_bounds: Rect,
        stroke_outset: f64,
        origin: Vec2,
        work: &OperationWorkMeter,
        filter: &mut dyn FnMut(&mut Vec<Rect>) -> Result<()>,
    ) -> Result<Vec<Rect>> {
        let ink = shaft_bounds.inflate(stroke_outset, stroke_outset) + origin;
        if self.is_empty() || !ink.is_finite() || ink.x0 > ink.x1 || ink.y0 > ink.y1 {
            return Ok(Vec::new());
        }
        // At zero outset an axis-aligned shaft can intersect a caption without any area.
        let centerline = ink.width() == 0.0 || ink.height() == 0.0;
        let mut holes = Vec::new();
        Self::query(&self.0, 0, ink, work, &mut |_, hole| {
            if centerline || hole.intersect(ink).area() > 0.0 {
                holes.push(hole - origin);
            }
        })?;
        if !holes.is_empty() {
            filter(&mut holes)?;
        }
        if holes.len() > 1 {
            work.charge_emit_work(holes.len().saturating_mul(holes.len().ilog2() as usize + 1))?;
            holes.sort_unstable_by(|a, b| a.x0.total_cmp(&b.x0).then(a.y0.total_cmp(&b.y0)));
        }
        Ok(holes)
    }

    /// Queries individual shaft runs, so long bent shafts pay for nearby captions only.
    pub fn path_holes(
        &self,
        path: &BezPath,
        outset: f64,
        work: &OperationWorkMeter,
    ) -> Result<Vec<Rect>> {
        self.segment_holes(path.segments(), outset, work)
    }

    /// Queries the painted shaft runs supplied by a typed geometry producer.
    #[doc(hidden)]
    pub fn segment_holes(
        &self,
        segments: impl IntoIterator<Item = PathSeg>,
        outset: f64,
        work: &OperationWorkMeter,
    ) -> Result<Vec<Rect>> {
        let mut hits = Vec::new();
        let mut query = |segment: PathSeg| {
            let region = segment.bounding_box().inflate(outset, outset);
            Self::query(&self.0, 0, region, work, &mut |index, bounds| {
                if matches!(segment, PathSeg::Line(l) if l.p0.x == l.p1.x || l.p0.y == l.p1.y)
                    || segment_intersects_rect(segment, bounds.inflate(outset, outset))
                {
                    hits.push(index);
                }
            })
        };
        let mut pending = None;
        for segment in segments {
            work.charge_emit_work(1)?;
            if let Some(previous) = pending {
                if let Some(joined) = join_straight(previous, segment) {
                    pending = Some(joined);
                    continue;
                }
                query(previous)?;
            }
            pending = Some(segment);
        }
        if let Some(last) = pending {
            query(last)?;
        }
        if hits.len() > 1 {
            work.charge_emit_work(hits.len().saturating_mul(hits.len().ilog2() as usize + 1))?;
            hits.sort_unstable();
            hits.dedup();
        }
        Ok(hits.into_iter().map(|index| self.0[index].bounds).collect())
    }
}

fn valid_hole(rect: &Rect) -> bool {
    rect.is_finite() && rect.x0 < rect.x1 && rect.y0 < rect.y1
}

fn touches(a: Rect, b: Rect) -> bool {
    a.x0 <= b.x1 && b.x0 <= a.x1 && a.y0 <= b.y1 && b.y0 <= a.y1
}

fn join_straight(a: PathSeg, b: PathSeg) -> Option<PathSeg> {
    let (PathSeg::Line(a), PathSeg::Line(b)) = (a, b) else {
        return None;
    };
    let span = Rect::from_points(a.p0, b.p1);
    (a.p1 == b.p0
        && (span.width() == 0.0 || span.height() == 0.0)
        && touches(span, Rect::from_points(a.p1, a.p1)))
    .then_some(PathSeg::Line(Line::new(a.p0, b.p1)))
}

/// Tests a shaft centerline against the rectangle expanded by the shaft's stroke outset.
pub fn path_intersects_rect(shaft: &BezPath, rect: Rect, stroke_outset: f64) -> bool {
    segments_intersect_rect(shaft.segments(), rect, stroke_outset)
}

/// Tests typed shaft runs against the rectangle expanded by the stroke outset.
#[doc(hidden)]
pub fn segments_intersect_rect(
    segments: impl IntoIterator<Item = PathSeg>,
    rect: Rect,
    stroke_outset: f64,
) -> bool {
    let ink = rect.inflate(stroke_outset, stroke_outset);
    segments
        .into_iter()
        .any(|segment| segment_intersects_rect(segment, ink))
}

fn segment_intersects_rect(segment: PathSeg, ink: Rect) -> bool {
    if ink.contains(segment.start()) || ink.contains(segment.end()) {
        return true;
    }
    let corners = [
        ink.origin(),
        (ink.x1, ink.y0).into(),
        (ink.x1, ink.y1).into(),
        (ink.x0, ink.y1).into(),
    ];
    (0..4).any(|i| {
        let side = Line::new(corners[i], corners[(i + 1) % 4]);
        !segment.intersect_line(side).is_empty()
    })
}

/// Tests the conservative marker envelope at a shaft endpoint against its cutouts.
pub fn marker_overlaps(holes: &[Rect], endpoint: Point, radius: f64) -> bool {
    let diameter = 2.0 * radius;
    let marker = Rect::from_center_size(endpoint, (diameter, diameter));
    holes
        .iter()
        .any(|hole| marker.intersect(*hole).area() > 0.0)
}

/// Opens a path that carries SVG markers independently of a clipped shaft.
pub fn open_marker_carrier(
    out: &mut impl SvgOutput,
    d: &str,
    work: &OperationWorkMeter,
) -> Result<()> {
    work.charge_emit_work(d.len().div_ceil(16))?;
    let _ = write!(
        out,
        r#"<path d="{}" fill="none" stroke="none" aria-hidden="true""#,
        escape_attr_display(d),
    );
    out.checkpoint()
}

/// Writes a clip path inside the caller's definitions. The frame includes all of the paint
/// bounds (including attached markers) and the holes, with the requested outward margin.
/// Overlapping holes subtract their union, and their input order does not affect the output.
pub fn write_definition(
    out: &mut impl SvgOutput,
    id: impl fmt::Display,
    paint_bounds: Rect,
    outset: f64,
    holes: &[Rect],
    work_meter: &OperationWorkMeter,
) -> Result<()> {
    if holes.len() > 1 {
        work_meter
            .charge_emit_work(holes.len().saturating_mul(holes.len().ilog2() as usize + 1))?;
    }
    let frame = clip_frame(paint_bounds, outset, holes)?;
    let gaps = holes.iter().copied().filter(valid_hole);
    let _ = write!(
        out,
        r#"<clipPath id="{}"><path clip-rule="evenodd" d=""#,
        escape_attr_display(id),
    );
    write_contour(out, frame, false);
    if holes.len() <= 1 {
        for gap in gaps {
            write_contour(out, gap, true);
        }
    } else {
        write_union(out, gaps.collect(), work_meter)?;
    }
    out.push_str(r#""/></clipPath>"#);
    out.checkpoint()
}

pub(crate) fn clip_frame(paint_bounds: Rect, outset: f64, holes: &[Rect]) -> Result<Rect> {
    let invalid_frame = || Error::InvalidModel {
        message: "invalid SVG shaft cutout frame".into(),
    };
    if !paint_bounds.is_finite() || !outset.is_finite() || outset < 0.0 {
        return Err(invalid_frame());
    }
    let frame = holes
        .iter()
        .copied()
        .filter(valid_hole)
        .fold(paint_bounds.abs(), |bounds, gap| bounds.union(gap))
        .inflate(outset, outset);
    if !frame.is_finite()
        || canonicalize_number(frame.x0) >= canonicalize_number(frame.x1)
        || canonicalize_number(frame.y0) >= canonicalize_number(frame.y1)
    {
        return Err(invalid_frame());
    }
    Ok(frame)
}

/// Writes a clip path in its own definitions element.
pub fn write_defs(
    out: &mut impl SvgOutput,
    id: impl fmt::Display,
    paint_bounds: Rect,
    outset: f64,
    holes: &[Rect],
    work_meter: &OperationWorkMeter,
) -> Result<()> {
    out.push_str("<defs>");
    write_definition(out, id, paint_bounds, outset, holes, work_meter)?;
    out.push_str("</defs>");
    out.checkpoint()
}

/// Writes a reference to a renderer-owned, fragment-safe cutout ID.
pub fn write_reference(out: &mut impl fmt::Write, id: impl fmt::Display) {
    let _ = write!(out, r#" clip-path="url(#{})""#, escape_attr_display(id));
}

fn write_contour(out: &mut impl SvgOutput, rect: Rect, hole: bool) {
    let (left, top, right, bottom) = (
        fmt_number(rect.x0),
        fmt_number(rect.y0),
        fmt_number(rect.x1),
        fmt_number(rect.y1),
    );
    if hole {
        let _ = write!(out, "M{left} {top}V{bottom}H{right}V{top}Z");
    } else {
        let _ = write!(out, "M{left} {top}H{right}V{bottom}H{left}Z");
    }
}

fn write_union(
    out: &mut impl SvgOutput,
    mut gaps: Vec<Rect>,
    work: &OperationWorkMeter,
) -> Result<()> {
    // Tile the union with disjoint rectangles. An overlap must never toggle the even-odd clip.
    let mut rows: Vec<_> = gaps.iter().flat_map(|gap| [gap.y0, gap.y1]).collect();
    rows.sort_unstable_by(f64::total_cmp);
    rows.dedup();
    gaps.sort_unstable_by(|a, b| a.x0.total_cmp(&b.x0));
    for row in rows.windows(2) {
        work.charge_emit_work(gaps.len())?;
        let (top, bottom) = (row[0], row[1]);
        let mut spans = gaps.iter().filter(|gap| gap.y0 < bottom && gap.y1 > top);
        let Some(first) = spans.next() else {
            continue;
        };
        let (mut left, mut right) = (first.x0, first.x1);
        for gap in spans {
            if gap.x0 > right {
                write_contour(out, Rect::new(left, top, right, bottom), true);
                left = gap.x0;
            }
            right = right.max(gap.x1);
        }
        write_contour(out, Rect::new(left, top, right, bottom), true);
        out.checkpoint()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{RenderResourcePolicy, ResourceLimitId};
    use crate::svg_output::BoundedSvgOutput;
    use kurbo::{BezPath, Point, Shape};

    #[test]
    fn caption_cutouts_select_host_and_foreign_ink_in_local_coordinates() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let origin = Vec2::new(11.0, 29.0);
        let host = Rect::new(5.0, -5.0, 15.0, 5.0);
        let foreign = Rect::new(58.0, 0.5, 75.0, 8.0);
        let clear = Rect::new(58.0, 9.0, 75.0, 18.0);
        let captions =
            CaptionCutouts::new([clear + origin, foreign + origin, host + origin], &work).unwrap();
        let d = "M0 0H100V20";
        let shaft = Rect::new(0.0, 0.0, 100.0, 20.0);
        assert_eq!(
            captions.shaft_holes(d, shaft, 1.0, origin, &work).unwrap(),
            [host, foreign]
        );
        assert_eq!(
            captions.shaft_holes(d, shaft, 0.0, origin, &work).unwrap(),
            [host]
        );
        assert!(!marker_overlaps(
            &[host, foreign],
            Point::new(100.0, 20.0),
            8.0
        ));
        assert!(marker_overlaps(
            &[host, foreign],
            Point::new(100.0, 20.0),
            30.0
        ));
    }

    #[test]
    fn caption_cutouts_query_horizontal_and_vertical_centerlines_without_a_stroke_outset() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let origin = Vec2::new(7.0, 23.0);
        let caption = Rect::new(5.0, 5.0, 15.0, 15.0);
        let clear = Rect::new(20.0, 20.0, 30.0, 30.0);
        let captions = CaptionCutouts::new([caption + origin, clear + origin], &work).unwrap();
        for (path, bounds) in [
            ("M0 10H40", Rect::new(0.0, 10.0, 40.0, 10.0)),
            ("M10 0V40", Rect::new(10.0, 0.0, 10.0, 40.0)),
        ] {
            assert_eq!(
                captions
                    .shaft_holes(path, bounds, 0.0, origin, &work)
                    .unwrap(),
                [caption]
            );
        }
    }

    #[test]
    fn caption_cutouts_select_only_rectangles_reached_by_a_typed_curve() {
        let hit = Rect::new(6.0, 2.0, 9.0, 3.0);
        let miss = Rect::new(0.0, 8.0, 2.0, 10.0);
        let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let captions = CaptionCutouts::new([hit, miss], &work).unwrap();
        let runs = [PathSeg::Quad(kurbo::QuadBez::new(
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
        ))];
        assert_eq!(captions.segment_holes(runs, 0.0, &work).unwrap(), [hit]);
        assert!(segments_intersect_rect(runs, hit, 0.0));
        assert!(!segments_intersect_rect(runs, miss, 0.0));
    }

    #[test]
    fn caption_cutouts_budget_scales_with_nearby_captions_in_a_single_column() {
        let work = OperationWorkMeter::new(
            RenderResourcePolicy::constrained()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 5_000)
                .unwrap(),
        );
        let box_at = |i| {
            let y = f64::from(i) * 40.0;
            Rect::new(-8.0, y, 8.0, y + 10.0)
        };
        let captions = CaptionCutouts::new((0..180).map(box_at), &work).unwrap();
        for i in 0..180 {
            let bounds = box_at(i);
            let start = bounds.y0 - 2.0;
            let end = bounds.y1 + 2.0;
            let path = format!("M0 {start}V{end}");
            let shaft = Rect::new(0.0, start, 0.0, end);
            assert_eq!(
                captions
                    .shaft_holes(&path, shaft, 1.0, Vec2::ZERO, &work)
                    .unwrap(),
                [bounds]
            );
        }
    }

    #[test]
    fn invalid_clip_frames_are_rejected_before_a_definition_is_written() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let bounds = Rect::new(0.0, 0.0, 20.0, 30.0);
        for (paint, outset, holes) in [
            (bounds, f64::INFINITY, &[bounds][..]),
            (bounds, -1.0, &[bounds][..]),
            (Rect::new(0.0, 0.0, f64::NAN, 30.0), 1.0, &[bounds][..]),
            (Rect::new(0.0, 0.0, f64::MAX, 30.0), f64::MAX, &[bounds][..]),
            (Rect::new(0.0, 0.0, 1e-8, 30.0), 0.0, &[][..]),
        ] {
            let mut svg = String::new();
            assert!(write_definition(&mut svg, "gap", paint, outset, holes, &work).is_err());
            assert!(svg.is_empty());
        }
    }

    #[test]
    fn one_cutout_preserves_the_paint_and_uses_the_output_budget() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let bounds = Rect::new(20.0, 30.0, 0.0, 0.0);
        let gap = Rect::new(5.0, 5.0, 10.0, 10.0);
        let mut svg = String::new();
        write_defs(&mut svg, "gap<&\"", bounds, 1.0, &[gap], &work).unwrap();
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let clip = doc.root_element().first_element_child().unwrap();
        assert_eq!(clip.attribute("id"), Some("gap<&\""));
        let shape = clip.first_element_child().unwrap();
        let path = BezPath::from_svg(shape.attribute("d").unwrap()).unwrap();
        assert_ne!(path.winding(Point::new(15.0, 10.0)), 0);
        assert_eq!(path.winding(Point::new(7.0, 7.0)), 0);

        let work = OperationWorkMeter::new(
            RenderResourcePolicy::constrained()
                .with_limit(ResourceLimitId::MaxSvgBytes, svg.len() - 1)
                .unwrap(),
        );
        let mut capped = BoundedSvgOutput::new(&work);
        assert!(write_defs(&mut capped, "gap<&\"", bounds, 1.0, &[gap], &work).is_err());
        assert!(capped.len() < svg.len());
    }

    #[test]
    fn transparency_requires_a_resolved_zero_alpha_paint() {
        for paint in [" none ", "Transparent", "#33445500", "rgb(1 2 3 / 0%)"] {
            assert!(is_transparent_paint(paint), "{paint}");
        }
        for paint in ["#33445501", "currentColor", "url(#paint)", ""] {
            assert!(!is_transparent_paint(paint), "{paint}");
        }
    }

    #[test]
    fn overlapping_cutouts_subtract_the_union_in_deterministic_order() {
        let mut holes = [
            Rect::new(5.0, 5.0, 20.0, 18.0),
            Rect::new(14.0, 10.0, 27.0, 22.0),
            Rect::new(35.0, 7.0, 38.0, 14.0),
        ];
        let render = |holes: &[Rect]| {
            let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
            let mut out = String::new();
            write_defs(
                &mut out,
                "cutout",
                Rect::new(0.0, 0.0, 30.0, 30.0),
                1.0,
                holes,
                &work,
            )
            .unwrap();
            out
        };
        let svg = render(&holes);
        holes.reverse();
        assert_eq!(render(&holes), svg);

        let doc = roxmltree::Document::parse(&svg).unwrap();
        let clip = doc.root_element().first_element_child().unwrap();
        let path = clip.first_element_child().unwrap();
        assert_eq!(path.attribute("clip-rule"), Some("evenodd"));
        let frame = BezPath::from_svg(path.attribute("d").unwrap()).unwrap();
        for point in [(8.0, 8.0), (16.0, 12.0), (22.0, 20.0), (36.0, 10.0)] {
            assert_eq!(frame.winding(Point::from(point)) % 2, 0, "{point:?}");
        }
        for point in [(0.0, 2.0), (23.0, 8.0), (29.0, 12.0), (37.0, 22.0)] {
            assert_ne!(frame.winding(Point::from(point)) % 2, 0, "{point:?}");
        }
    }
}
