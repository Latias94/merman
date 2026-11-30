use super::super::{
    C4RelLayout, C4RoutedRelation,
    routed_text::relation_label_plate,
    theme::{literal_color, readable_opaque_background},
};
use super::{RelationInk, captions::CaptionIndex, write_relation_markers};
use base64::{display::Base64Display, engine::general_purpose::STANDARD};
use kurbo::{BezPath, Rect, Vec2};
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
    pub(super) centerline: Option<&'a str>,
}

pub(super) fn parse_shaft(d: &str, work: &OperationWorkMeter) -> Result<BezPath> {
    work.charge_emit_work(d.len().div_ceil(16))?;
    BezPath::from_svg(d).map_err(|error| Error::InvalidModel {
        message: format!("c4: invalid canonical shaft: {error}"),
    })
}

pub(super) fn write_shaft(
    out: &mut impl SvgOutput,
    (route, geometry): (&C4RoutedRelation, Option<&BezPath>),
    paint: ShaftPaint<'_>,
    diagram_id: SvgId<'_>,
    clip: (&str, root_svg::DiagramBounds, &CaptionIndex),
    points: &mut Vec<u8>,
    work_meter: &OperationWorkMeter,
) -> Result<()> {
    let (id, viewport, captions) = clip;
    let width = paint
        .outline
        .map_or(paint.width, |(_, width)| paint.width.max(width));
    let cutouts = if let Some(geometry) = geometry.filter(|_| !captions.is_empty()) {
        captions.for_shaft(geometry, width / 2.0, paint.marker_reach, work_meter)?
    } else {
        Default::default()
    };
    let clip_id = (!cutouts.holes.is_empty()).then_some(id);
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
            &cutouts.holes,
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
    let _ = write!(
        out,
        "{}",
        merman_render_core::rough_svg::RoughCenterlineAttribute(paint.centerline)
    );
    write_shaft_clip(out, diagram_id, clip_id);
    let markers = |separate| {
        std::array::from_fn(|i| {
            paint.markers[i].filter(|_| cutouts.separate_markers[i] == separate)
        })
    };
    write_relation_markers(out, diagram_id, markers(false))?;
    out.push_str("/>");
    out.checkpoint()?;
    let separate = markers(true);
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

struct LabelBacking {
    bounds: Rect,
    fill: Color,
    plate: TransparentCanvasCaption,
    outline_text: bool,
}

fn label_backing(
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

pub(super) fn caption_box(
    relation: &C4RelLayout,
    route: &C4RoutedRelation,
    background: Option<Color>,
    ink: &str,
) -> Option<Rect> {
    let origin = route.label_origin.as_ref()?;
    let cutout = route.shaft_cutout?;
    if let Some(backing) = label_backing(relation, route, background, ink) {
        return Some(cutout.union(backing.bounds + Vec2::new(origin.x, origin.y)));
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
        let work = OperationWorkMeter::new(
            merman_render_core::resources::RenderResourcePolicy::constrained(),
        );
        let captions = CaptionIndex::new(
            [
                Rect::new(15.0, 12.0, 33.0, 18.0),
                Rect::new(25.0, 13.0, 61.0, 17.0),
                Rect::new(40.0, 16.0, 45.0, 19.0),
                Rect::new(2.0, 20.0, 10.0, 28.0),
            ]
            .into_iter(),
            &work,
        )
        .unwrap();
        let mut svg = "<svg>".to_owned();
        let path = parse_shaft(&route.path, &work).unwrap();
        write_shaft(
            &mut svg,
            (&route, Some(&path)),
            ShaftPaint {
                stroke: "#94A3B8",
                width: 1.5,
                outline: Some((Color::rgb(20, 27, 37), 2.8)),
                markers: [Some("tail"), Some("tip")],
                marker_reach: 12.0,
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
        let document = roxmltree::Document::parse(&svg).unwrap();
        let clip = document
            .descendants()
            .find(|node| node.has_tag_name("clipPath"))
            .unwrap();
        assert_eq!(clip.attribute("id"), Some("c4-caption"));
        let hole = clip.first_element_child().unwrap();
        assert_eq!(hole.attribute("clip-rule"), Some("evenodd"));
        let region = kurbo::BezPath::from_svg(hole.attribute("d").unwrap()).unwrap();
        use kurbo::Shape as _;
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
