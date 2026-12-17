use super::super::{
    C4PaintedShaft, C4RelLayout, C4RoutedRelation,
    routed_text::relation_label_plate,
    theme::{literal_color, readable_opaque_background},
};
use super::{RelationInk, write_relation_markers};
use base64::{display::Base64Display, engine::general_purpose::STANDARD};
use kurbo::{BezPath, ParamCurve, PathSeg, Rect, Shape, Vec2};
use merman_render_core::{
    Error, LayoutPoint, Result,
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    root_svg,
    svg_css::{SvgId, scoped_svg_id},
    svg_output::{SvgOutput, cutout},
    theme_svg::edge_label_background::TransparentCanvasCaption,
    xml::escape_attr_display,
};
use merman_theme_contract::v2::{Color, EdgeLabelBackground};

pub(super) struct ShaftPaint<'a> {
    pub(super) stroke: &'a str,
    pub(super) width: f64,
    pub(super) outline: Option<(Color, f64)>,
    pub(super) markers: [Option<&'a str>; 2],
    pub(super) marker_reach: f64,
    #[cfg(feature = "rough-svg")]
    pub(super) centerline: Option<&'a str>,
}

pub(in crate::c4) enum ShaftGeometry<'a> {
    Recorded(&'a C4PaintedShaft),
    Parsed(BezPath),
}

impl ShaftGeometry<'_> {
    pub(super) fn from_svg(d: &str, work: &OperationWorkMeter) -> Result<Self> {
        work.charge_emit_work(d.len().div_ceil(16))?;
        BezPath::from_svg(d)
            .map(Self::Parsed)
            .map_err(|error| Error::InvalidModel {
                message: format!("c4: invalid canonical shaft: {error}"),
            })
    }

    pub(in crate::c4) fn segments(&self) -> impl Iterator<Item = PathSeg> + '_ {
        let (recorded, elements) = match self {
            Self::Recorded(shaft) => (shaft.segments.as_slice(), &[][..]),
            Self::Parsed(path) => (&[][..], path.elements()),
        };
        recorded
            .iter()
            .map(|segment| segment.path)
            .chain(kurbo::segments(elements.iter().copied()))
    }

    pub(super) fn bounds(&self) -> Rect {
        match self {
            Self::Recorded(shaft) => shaft.bounds,
            Self::Parsed(path) => path.bounding_box(),
        }
    }

    pub(super) fn traversal_units(&self) -> usize {
        match self {
            Self::Recorded(shaft) => shaft.segments.len(),
            Self::Parsed(path) => path.elements().len(),
        }
    }

    pub(in crate::c4) fn terminals(&self) -> [Option<PathSeg>; 2] {
        match self {
            Self::Recorded(shaft) => [shaft.segments.first(), shaft.segments.last()]
                .map(|segment| segment.map(|s| s.path)),
            Self::Parsed(path) => {
                let mut segments = path.segments();
                let first = segments.next();
                [first, segments.last().or(first)]
            }
        }
    }
}

pub(super) fn write_shaft(
    out: &mut impl SvgOutput,
    (route, geometry): (&C4RoutedRelation, Option<&ShaftGeometry<'_>>),
    paint: ShaftPaint<'_>,
    diagram_id: SvgId<'_>,
    clip: (&str, root_svg::DiagramBounds, &cutout::CaptionCutouts),
    points: &mut Vec<u8>,
    work_meter: &OperationWorkMeter,
) -> Result<()> {
    let (id, viewport, captions) = clip;
    let width = paint
        .outline
        .map_or(paint.width, |(_, width)| paint.width.max(width));
    let holes = if let Some(geometry) = geometry.filter(|_| !captions.is_empty()) {
        captions.segment_holes(geometry.segments(), width / 2.0, work_meter)?
    } else {
        Vec::new()
    };
    let clip_id = (!holes.is_empty()).then_some(id);
    if let Some(id) = clip_id {
        let bounds = Rect::new(
            viewport.min_x,
            viewport.min_y,
            viewport.min_x + viewport.width,
            viewport.min_y + viewport.height,
        );
        cutout::write_defs(
            out,
            scoped_svg_id(diagram_id, id),
            bounds,
            1.0,
            &holes,
            work_meter,
        )?;
    }
    if let Some((outline, width)) = paint.outline {
        // Both strokes share the union of caption gaps.
        let _ = write!(
            out,
            r#"<path class="c4-relation-outline" pointer-events="none" fill="none" stroke-width="{}" stroke="{outline}" d="{}""#,
            fmt(width),
            escape_attr_display(&route.path),
        );
        write_shaft_clip(out, diagram_id, clip_id);
        out.push_str("/>");
        out.checkpoint()?;
    }
    points.clear();
    serde_json::to_writer(&mut *points, &route.points).map_err(|error| Error::InvalidModel {
        message: format!("c4: failed to encode canonical relation points: {error}"),
    })?;
    let points = Base64Display::new(points, &STANDARD);
    let _ = write!(
        out,
        r#"<path data-et="edge" data-id="{}" data-points="{points}" fill="none" stroke-width="{}" stroke="{}" d="{}""#,
        escape_attr_display(&route.id),
        fmt(paint.width),
        escape_attr_display(paint.stroke),
        escape_attr_display(&route.path),
    );
    #[cfg(feature = "rough-svg")]
    let _ = write!(
        out,
        "{}",
        merman_render_core::rough_svg::RoughCenterlineAttribute(paint.centerline)
    );
    write_shaft_clip(out, diagram_id, clip_id);
    let mut attached = paint.markers;
    let mut separate = [None; 2];
    if let Some(geometry) = geometry.filter(|_| clip_id.is_some())
        && attached.iter().any(Option::is_some)
    {
        let [first, last] = geometry.terminals();
        let endpoints = [first.map(|s| s.start()), last.map(|s| s.end())];
        for (index, endpoint) in endpoints.into_iter().enumerate() {
            if attached[index].is_some()
                && endpoint
                    .is_some_and(|end| cutout::marker_overlaps(&holes, end, paint.marker_reach))
            {
                separate[index] = attached[index].take();
            }
        }
    }
    write_relation_markers(out, diagram_id, attached)?;
    out.push_str("/>");
    out.checkpoint()?;
    if separate.iter().any(Option::is_some) {
        // The same path preserves the SVG marker orientation at both endpoints.
        // The SVG audit reads the copied shaft width from this marker carrier.
        let _ = write!(
            out,
            r#"<path class="c4-relation-markers" aria-hidden="true" pointer-events="none" fill="none" stroke="{}" stroke-opacity="0" stroke-width="{}" d="{}""#,
            escape_attr_display(paint.stroke),
            fmt(paint.width),
            escape_attr_display(&route.path),
        );
        write_relation_markers(out, diagram_id, separate)?;
        out.push_str("/>");
    }
    out.checkpoint()
}

fn write_shaft_clip(out: &mut impl SvgOutput, diagram_id: SvgId<'_>, id: Option<&str>) {
    if let Some(id) = id {
        cutout::write_reference(out, scoped_svg_id(diagram_id, id));
    }
}

pub(in crate::c4) struct LabelBacking {
    pub(in crate::c4) bounds: Rect,
    pub(in crate::c4) fill: Color,
    plate: TransparentCanvasCaption,
    pub(in crate::c4) outline_text: bool,
}

pub(in crate::c4) fn label_backing(
    relation: &C4RelLayout,
    route: &C4RoutedRelation,
    background: Option<Color>,
    ink: &str,
) -> Option<LabelBacking> {
    let background = background?;
    let ink = literal_color(ink);
    let fill = readable_opaque_background(background, ink);
    Some(LabelBacking {
        bounds: relation_label_plate(relation, route.label_reference.as_deref())?,
        fill,
        plate: TransparentCanvasCaption::resolve(
            EdgeLabelBackground::Auto,
            Color::TRANSPARENT,
            Color::TRANSPARENT,
            fill,
        )?,
        outline_text: ink.is_some_and(|ink| ink.channels()[3] == u8::MAX),
    })
}

pub(in crate::c4) fn caption_box(
    relation: &C4RelLayout,
    route: &C4RoutedRelation,
    has_backing: bool,
    ink: &str,
) -> Option<Rect> {
    let origin = route.label_origin.as_ref()?;
    let cutout = route.shaft_cutout?;
    if has_backing
        && let Some(plate) = relation_label_plate(relation, route.label_reference.as_deref())
    {
        return Some(cutout.union(plate + Vec2::new(origin.x, origin.y)));
    }
    (!cutout::is_transparent_paint(ink)).then_some(cutout)
}

pub(super) fn open_label(
    out: &mut impl SvgOutput,
    relation: &C4RelLayout,
    route: &C4RoutedRelation,
    origin: &LayoutPoint,
    background: Option<Color>,
    ink: RelationInk<'_>,
) -> Result<()> {
    let _ = write!(
        out,
        r#"<g class="edgeLabel"><g class="label" data-id="{}" transform="translate({}, {})""#,
        escape_attr_display(&route.id),
        fmt(origin.x),
        fmt(origin.y),
    );
    let backing = label_backing(relation, route, background, ink.color);
    // The outline also keeps substituted glyphs readable outside the measured backplate.
    let outline = backing.as_ref().map_or(ink.outline, |backing| {
        backing.outline_text.then_some(backing.fill)
    });
    if let Some(outline) = outline {
        let _ = write!(
            out,
            r#" stroke="{outline}" stroke-width="1.5" stroke-linejoin="round" paint-order="stroke""#,
        );
    }
    out.push('>');
    if let Some(backing) = backing {
        let _ = backing
            .plate
            .write_footprint(out, backing.bounds, "c4-relation-label-background");
    }
    out.checkpoint()
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_render_core::{resources::RenderResourcePolicy, svg_output::BoundedSvgOutput};

    #[test]
    fn unlabeled_shaft_and_outline_subtract_foreign_caption_union_and_keep_markers() {
        let route = C4RoutedRelation {
            id: "c4-rel-0".into(),
            path: "M0 15H6H20H54H60".into(),
            points: vec![
                LayoutPoint { x: 0.0, y: 15.0 },
                LayoutPoint { x: 60.0, y: 15.0 },
            ],
            label_origin: None,
            label_reference: None,
            shaft_cutout: None,
        };
        let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
        let captions = cutout::CaptionCutouts::new(
            [
                Rect::new(15.0, 12.0, 33.0, 18.0),
                Rect::new(25.0, 13.0, 61.0, 17.0),
                Rect::new(40.0, 16.0, 45.0, 19.0),
                Rect::new(2.0, 20.0, 10.0, 28.0),
            ],
            &work,
        )
        .unwrap();
        let write = |geometry: &ShaftGeometry<'_>| {
            let mut svg = BoundedSvgOutput::new(&work);
            svg.push_str("<svg>");
            write_shaft(
                &mut svg,
                (&route, Some(geometry)),
                ShaftPaint {
                    stroke: "#94A3B8",
                    width: 1.5,
                    outline: Some((Color::rgb(20, 27, 37), 2.8)),
                    markers: [Some("tail"), Some("tip")],
                    marker_reach: 12.0,
                    #[cfg(feature = "rough-svg")]
                    centerline: None,
                },
                SvgId::new("c4").unwrap(),
                (
                    "caption",
                    root_svg::DiagramBounds::from_view_box(0.0, 0.0, 65.0, 30.0),
                    &captions,
                ),
                &mut Vec::new(),
                &work,
            )
            .unwrap();
            svg.push_str("</svg>");
            svg.finish().unwrap()
        };
        let shaft = C4PaintedShaft {
            bounds: Rect::new(0.0, 15.0, 60.0, 15.0),
            segments: [(0.0, 6.0), (6.0, 20.0), (20.0, 54.0), (54.0, 60.0)]
                .into_iter()
                .map(|(x0, x1)| {
                    super::super::super::C4ShaftSegment::new(
                        kurbo::Line::new((x0, 15.0), (x1, 15.0)).into(),
                    )
                })
                .collect(),
            markers: [None; 2],
        };
        let svg = write(&ShaftGeometry::Recorded(&shaft));
        assert_eq!(
            svg,
            write(&ShaftGeometry::from_svg(&route.path, &work).unwrap())
        );
        let document = roxmltree::Document::parse(&svg).unwrap();
        let clip = document
            .descendants()
            .find(|node| node.has_tag_name("clipPath"))
            .unwrap();
        assert_eq!(clip.attribute("id"), Some("c4-caption"));
        let hole = clip.first_element_child().unwrap();
        assert_eq!(hole.attribute("clip-rule"), Some("evenodd"));
        let region = kurbo::BezPath::from_svg(hole.attribute("d").unwrap()).unwrap();
        for x in [20.0, 29.0, 50.0, 60.0] {
            assert_eq!(region.winding((x, 15.0).into()) % 2, 0);
        }
        assert_eq!(region.winding((42.0, 18.0).into()) % 2, 0);
        for point in [(7.0, 15.0), (8.0, 22.0)] {
            assert_ne!(region.winding(point.into()) % 2, 0);
        }
        let paths: Vec<_> = document
            .root_element()
            .children()
            .filter(|node| node.has_tag_name("path"))
            .collect();
        let [outline, shaft, markers] = paths.as_slice() else {
            panic!("expected an outline, a shaft and a marker carrier");
        };
        for path in [outline, shaft] {
            assert_eq!(path.attribute("clip-path"), Some("url(#c4-caption)"));
            assert_eq!(path.attribute("d"), Some(route.path.as_str()));
        }
        assert_eq!(shaft.attribute("marker-start"), Some("url(#c4-tail)"));
        assert!(shaft.attribute("marker-end").is_none());
        assert_eq!(markers.attribute("d"), shaft.attribute("d"));
        assert_eq!(markers.attribute("marker-end"), Some("url(#c4-tip)"));
        assert_eq!(markers.attribute("class"), Some("c4-relation-markers"));
        assert_eq!(
            markers.attribute("stroke-width"),
            shaft.attribute("stroke-width")
        );
        assert_eq!(markers.attribute("aria-hidden"), Some("true"));
        assert_eq!(markers.attribute("stroke-opacity"), Some("0"));
        assert!(markers.attribute("clip-path").is_none());
    }
}
