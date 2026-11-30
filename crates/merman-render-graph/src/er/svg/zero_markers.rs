use super::super::{
    ErCssBinding,
    markers::{er_zero_marker_circle, marker_axis},
};
use kurbo::{BezPath, Circle, PathSeg, Rect, Shape};
use merman_markup::theme_color::{ColorChannel, ThemeColor};
use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    LayoutEdge, Result,
    number_format::canonical_number as fmt,
    resources::OperationWorkMeter,
    svg_output::{SvgOutput, cutout},
    xml::{escape_attr, escape_attr_display},
};
use merman_theme_contract::v2::Color;
use std::borrow::Cow;

pub(super) fn background<'a>(
    config: &'a PresentationConfig,
    binding: &'a ErCssBinding,
    canvas_background: Option<Color>,
    canvas_has_texture: bool,
    canonical: bool,
) -> Cow<'a, str> {
    if canvas_has_texture {
        return Cow::Borrowed("none");
    }
    if let Some(color) = canvas_background {
        return if color.channels()[3] == u8::MAX {
            Cow::Owned(color.to_string())
        } else {
            Cow::Borrowed("none")
        };
    }
    // Shoal can reveal the actual host through a cutout when it has no known canvas color.
    if canonical || binding.native.is_some() {
        return Cow::Borrowed("none");
    }
    let neo = binding.render_settings.diagram_look == "neo";
    let dark = matches!(
        config.get_str("theme"),
        Some("dark" | "neo-dark" | "redux-dark" | "redux-dark-color")
    );
    let configured = config.get_str("themeVariables.background");
    let background = if config.explicit_config_owns_path("themeVariables.background") {
        configured.unwrap_or("none")
    } else if neo {
        &binding.main_bkg
    } else if dark {
        configured.unwrap_or("#1f2020")
    } else {
        "white"
    };
    if ThemeColor::parse(background).is_ok_and(|color| color.channel(ColorChannel::Alpha) == 1.0) {
        Cow::Borrowed(background)
    } else {
        Cow::Borrowed("none")
    }
}

#[derive(Default)]
pub(super) enum MarkerCutout<'a> {
    #[default]
    None,
    Mask(&'a str),
    Clips(u8),
}

impl MarkerCutout<'_> {
    pub(super) fn write_mask_reference(&self, out: &mut impl SvgOutput) {
        if let Self::Mask(id) = self {
            let _ = write!(out, r#" mask="url(#{})""#, escape_attr_display(id));
        }
    }

    pub(super) fn close(&self, out: &mut impl SvgOutput) {
        if let Self::Clips(count) = self {
            for _ in 0..*count {
                out.push_str("</g>");
            }
        }
    }
}

pub(super) fn open_cutout<'a>(
    out: &mut impl SvgOutput,
    id: &'a str,
    d: &str,
    edge: &LayoutEdge,
    binding: &ErCssBinding,
    canonical: bool,
    work_meter: &OperationWorkMeter,
) -> Result<MarkerCutout<'a>> {
    let neo = binding.render_settings.diagram_look == "neo";
    let markers = [&edge.start_marker, &edge.end_marker].map(|marker| {
        marker
            .as_deref()
            .and_then(|marker| er_zero_marker_circle(marker, canonical, neo))
    });
    if markers.iter().all(Option::is_none) {
        return Ok(MarkerCutout::None);
    }
    work_meter.charge(d.len())?;
    let Ok(path) = BezPath::from_svg(d) else {
        return Ok(MarkerCutout::None);
    };
    let scale = if neo || canonical {
        1.0
    } else {
        binding
            .native
            .as_ref()
            .map_or(1.0, |style| style.connector_width)
    };
    let stroke_width = if neo {
        binding.neo_marker_stroke_width
    } else {
        1.0
    };
    let mut terminals = [None; 2];
    for segment in path.segments() {
        if terminals[0].is_none() {
            terminals[0] = circle_on_segment(segment, markers[0], scale, stroke_width);
        }
        if let Some(circle) = circle_on_segment(
            segment.reverse(),
            markers[1].map(|(offset, radius)| (-offset, radius)),
            scale,
            stroke_width,
        ) {
            terminals[1] = Some(circle);
        }
    }
    if terminals.iter().all(Option::is_none) {
        return Ok(MarkerCutout::None);
    }
    // The cutout applies to the shaft and its attached markers. Keep the entire glyph viewport
    // inside the frame, then subtract the union of the circle interiors.
    let outer_margin = 57.0 * scale + stroke_width;
    let outer = path.bounding_box().inflate(outer_margin, outer_margin);
    if canonical {
        let count = open_clips(out, id, outer, terminals);
        out.checkpoint()?;
        return Ok(MarkerCutout::Clips(count));
    }
    let _ = write!(
        out,
        r##"<defs><mask id="{}" maskUnits="userSpaceOnUse" maskContentUnits="userSpaceOnUse" mask-type="luminance" x="{}" y="{}" width="{}" height="{}"><rect x="{}" y="{}" width="{}" height="{}" fill="#fff"/>"##,
        escape_attr(id),
        fmt(outer.x0),
        fmt(outer.y0),
        fmt(outer.width()),
        fmt(outer.height()),
        fmt(outer.x0),
        fmt(outer.y0),
        fmt(outer.width()),
        fmt(outer.height()),
    );
    for circle in terminals.into_iter().flatten() {
        let _ = write!(
            out,
            r##"<circle cx="{}" cy="{}" r="{}" fill="#000"/>"##,
            fmt(circle.center.x),
            fmt(circle.center.y),
            fmt(circle.radius),
        );
    }
    out.push_str("</mask></defs>");
    out.checkpoint()?;
    Ok(MarkerCutout::Mask(id))
}

fn open_clips(out: &mut impl SvgOutput, id: &str, frame: Rect, circles: [Option<Circle>; 2]) -> u8 {
    // Two disjoint holes share one even-odd frame. Intersecting the two inverse clips
    // keeps their overlap transparent as well.
    if let [Some(a), Some(b)] = circles
        && a.center.distance(b.center) < a.radius + b.radius
    {
        let inner_id = format!("{id}-2");
        out.push_str("<defs>");
        write_clip(out, id, frame, [a]);
        write_clip(out, &inner_id, frame, [b]);
        out.push_str("</defs><g");
        cutout::write_reference(out, id);
        out.push_str("><g");
        cutout::write_reference(out, inner_id);
        out.push('>');
        2
    } else {
        out.push_str("<defs>");
        write_clip(out, id, frame, circles.into_iter().flatten());
        out.push_str("</defs><g");
        cutout::write_reference(out, id);
        out.push('>');
        1
    }
}

fn write_clip(
    out: &mut impl SvgOutput,
    id: &str,
    frame: Rect,
    circles: impl IntoIterator<Item = Circle>,
) {
    let _ = write!(
        out,
        r#"<clipPath id="{}"><path clip-rule="evenodd" d="M{} {}H{}V{}H{}Z"#,
        escape_attr_display(id),
        fmt(frame.x0),
        fmt(frame.y0),
        fmt(frame.x1),
        fmt(frame.y1),
        fmt(frame.x0),
    );
    for c in circles {
        let (left, right, y, radius) = (
            fmt(c.center.x - c.radius),
            fmt(c.center.x + c.radius),
            fmt(c.center.y),
            fmt(c.radius),
        );
        let _ = write!(
            out,
            "M{left} {y}A{radius} {radius} 0 0 0 {right} {y}A{radius} {radius} 0 0 0 {left} {y}Z"
        );
    }
    out.push_str(r#""/></clipPath>"#);
}

fn circle_on_segment(
    segment: PathSeg,
    marker: Option<(f64, f64)>,
    scale: f64,
    stroke_width: f64,
) -> Option<Circle> {
    let (offset, radius) = marker?;
    let radius = (radius - stroke_width / 2.0) * scale;
    if radius <= 0.0 {
        return None;
    }
    let (reference, direction) = marker_axis(segment)?;
    Some(Circle::new(
        reference + direction * (offset * scale),
        radius,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::Point;
    use merman_render_core::resources::RenderResourcePolicy;

    #[test]
    fn overlapping_zero_marker_interiors_stay_subtracted() {
        let config = PresentationConfig::default();
        let binding = ErCssBinding::resolve(config.as_value());
        let edge = LayoutEdge {
            id: "edge".into(),
            from: "A".into(),
            to: "B".into(),
            from_cluster: None,
            to_cluster: None,
            points: Vec::new(),
            label: None,
            start_label_left: None,
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: Some("ZERO_OR_ONE_START".into()),
            end_marker: Some("ZERO_OR_ONE_END".into()),
            stroke_dasharray: None,
        };
        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let mut out = String::from("<svg>");
        let cutout = open_cutout(
            &mut out,
            "overlap",
            "M0 20L20 20",
            &edge,
            &binding,
            true,
            &work,
        )
        .unwrap();
        assert!(matches!(cutout, MarkerCutout::Clips(2)));
        out.push_str(r#"<path id="shaft" d="M0 20H20"/>"#);
        cutout.close(&mut out);
        out.push_str("</svg>");
        let document = roxmltree::Document::parse(&out).unwrap();
        let shaft = document
            .descendants()
            .find(|node| node.attribute("id") == Some("shaft"))
            .unwrap();
        let mut parents = shaft.ancestors().skip(1);
        for id in ["overlap-2", "overlap"] {
            let reference = format!("url(#{id})");
            assert_eq!(
                parents.next().unwrap().attribute("clip-path"),
                Some(reference.as_str())
            );
            let clip = document
                .descendants()
                .find(|node| node.has_tag_name("clipPath") && node.attribute("id") == Some(id))
                .unwrap()
                .first_element_child()
                .unwrap();
            assert_eq!(clip.attribute("clip-rule"), Some("evenodd"));
            let path = BezPath::from_svg(clip.attribute("d").unwrap()).unwrap();
            assert_eq!(path.winding(Point::new(10.0, 20.0)) % 2, 0);
            assert_ne!(path.winding(Point::new(10.0, 30.0)) % 2, 0);
        }
    }
}
