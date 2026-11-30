use std::collections::hash_map::Entry;

use kurbo::{BezPath, PathSeg, Rect, Vec2};
use merman_render_core::{
    Result,
    resources::OperationWorkMeter,
    svg_edge_parity::edge_path::outward_marker_contact,
    svg_output::{SvgOutput, cutout::segments_intersect_rect},
    theme_svg::{
        contrast::{self, Backdrop, GRAPHIC_CONTRAST, InkResolver, SurfaceStack},
        edge_label_background::literal_fill,
    },
};
use merman_theme_contract::v2::Color;
use rustc_hash::FxHashMap;

use crate::class::ClassRelationThemePlan;

use super::{
    SvgDiagramId,
    bounds::class_marker_paint_bounds_at,
    defs::{ClassMarkerPaintSpec, ClassRelationPaint},
};

type MarkerInkKey<'a> = (u32, &'a str, Option<[u8; 4]>);

#[derive(Default)]
pub(super) struct ClassEdgeInk<'a> {
    pub shaft: Option<ClassRelationPaint<'a>>,
    pub markers: [Option<(ClassRelationPaint<'a>, Rect)>; 2],
}

pub(super) struct ClassRelationInk<'a> {
    surfaces: SurfaceStack<'a>,
    resolver: InkResolver,
    fill: Color,
    preferred: &'a str,
    underlay: Vec<Backdrop>,
    marker_defs: FxHashMap<MarkerInkKey<'a>, usize>,
    work: &'a OperationWorkMeter,
}

impl<'a> ClassRelationInk<'a> {
    pub(super) fn new(
        theme: &'a ClassRelationThemePlan,
        work: &'a OperationWorkMeter,
    ) -> Result<Option<Self>> {
        let Some((canvas, has_canvas)) = theme.relation_canvas else {
            return Ok(None);
        };
        let fill = theme.cluster_css_defaults().0;
        let preferred = theme.relation_css_default();
        work.charge_emit_work(fill.len().saturating_add(preferred.len()).div_ceil(32))?;
        let Some(fill) = literal_fill(fill) else {
            return Ok(None);
        };
        let canvas = Backdrop::new(canvas, has_canvas);
        let alpha = fill.channels()[3];
        let samples = [canvas.over(fill, 1.0, true), canvas];
        if (alpha == 0 && !has_canvas)
            || (matches!(alpha, 0 | u8::MAX)
                && contrast::resolve(
                    preferred,
                    &samples[..1 + usize::from(has_canvas)],
                    GRAPHIC_CONTRAST,
                )
                .is_none_or(|(ink, outline)| ink == preferred && outline.is_none()))
        {
            return Ok(None);
        }
        Ok(Some(Self {
            surfaces: SurfaceStack::new(canvas, work),
            resolver: InkResolver::default(),
            fill,
            preferred,
            underlay: Vec::new(),
            marker_defs: FxHashMap::default(),
            work,
        }))
    }

    pub(super) fn push_namespace(&mut self, bounds: Rect) -> Result<()> {
        let contour = bounds.to_rounded_rect(0.0);
        if !self
            .surfaces
            .push_fill(contour, self.fill, 1.0, true, &mut self.underlay)?
        {
            // A translucent frame can span different underlays. Bound its composite over
            // any underlay when the contour cannot be represented by one background.
            let backdrop = Backdrop::new(Color::TRANSPARENT, false).over(self.fill, 1.0, true);
            self.surfaces.push(contour, backdrop)?;
        }
        Ok(())
    }

    pub(super) fn paint(
        &mut self,
        (d, recorded): (&str, &[PathSeg]),
        bounds: Rect,
        origin: Vec2,
        outset: f64,
        markers: [Option<ClassMarkerPaintSpec>; 2],
    ) -> Result<ClassEdgeInk<'a>> {
        self.work
            .charge_emit_work(recorded.len().saturating_add(1))?;
        let reach = markers
            .into_iter()
            .flatten()
            .map(ClassMarkerPaintSpec::conservative_radius)
            .fold(outset, f64::max);
        if !self
            .surfaces
            .has_authored_surface(bounds.inflate(reach, reach) + origin)
        {
            return Ok(ClassEdgeInk::default());
        }
        let fallback;
        let segments = if recorded.is_empty() {
            self.work.charge_emit_work(d.len().div_ceil(16))?;
            let Ok(path) = BezPath::from_svg(d) else {
                return Ok(ClassEdgeInk::default());
            };
            self.work.charge_emit_work(path.elements().len())?;
            fallback = path.segments().collect::<Vec<_>>();
            &fallback[..]
        } else {
            recorded
        };
        let mut ink = ClassEdgeInk::default();
        if outset > 0.0 {
            ink.shaft = self.resolver.paint(
                &self.surfaces,
                bounds.inflate(outset, outset) + origin,
                self.preferred,
                GRAPHIC_CONTRAST,
                |rect| {
                    self.work.charge_emit_work(segments.len())?;
                    Ok(segments_intersect_rect(
                        segments.iter().copied(),
                        rect - origin,
                        outset,
                    ))
                },
            )?;
        }
        for (index, marker) in markers.into_iter().enumerate() {
            let Some(marker) = marker else { continue };
            self.work.charge_emit_work(segments.len())?;
            let start = index == 0;
            let contact = |&segment| outward_marker_contact(segment, start);
            let endpoint = if start {
                segments.iter().find_map(contact)
            } else {
                segments.iter().rev().find_map(contact)
            };
            if let Some((anchor, outward)) = endpoint {
                // Class uses orient="auto" at both ends, including start glyphs that point left.
                let tangent = if start { -outward } else { outward };
                if let Some(bounds) = class_marker_paint_bounds_at(
                    (anchor.x, anchor.y),
                    (tangent.x, tangent.y),
                    marker,
                    (origin.x, origin.y),
                ) {
                    let rect = Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y);
                    ink.markers[index] = self
                        .resolver
                        .paint(
                            &self.surfaces,
                            rect,
                            self.preferred,
                            GRAPHIC_CONTRAST,
                            |_| Ok(true),
                        )?
                        .map(|paint| (paint, rect));
                }
            }
        }
        Ok(ink)
    }

    pub(super) fn marker(
        &mut self,
        out: &mut impl SvgOutput,
        diagram_id: SvgDiagramId<'_>,
        class: &str,
        marker: ClassMarkerPaintSpec,
        paint: ClassRelationPaint<'a>,
    ) -> Result<usize> {
        let key = (marker.key(), paint.0, paint.1.map(Color::channels));
        let slot = self.marker_defs.len();
        match self.marker_defs.entry(key) {
            Entry::Occupied(entry) => Ok(*entry.get()),
            Entry::Vacant(entry) => {
                marker.write_definition(
                    out,
                    format_args!("{diagram_id}_class-marker-ink-{slot}"),
                    class,
                    true,
                    Some(paint),
                )?;
                Ok(*entry.insert(slot))
            }
        }
    }
}
