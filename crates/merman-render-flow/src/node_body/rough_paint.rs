#[cfg(feature = "canonical-edge-paint")]
use std::cell::Cell;
use std::{borrow::Cow, fmt::Write as _};

use merman_render_core::{
    mermaid_style::visit_parsed_style_declarations, number_format::canonical_number as fmt,
    svg_output::SvgOutput,
};

use super::escape_attr;
#[cfg(feature = "canonical-edge-paint")]
use crate::document::FlowchartDocumentId;

/// One node's backing paint and the local clip IDs for its painted parts.
pub(crate) struct RoughBacking<'a> {
    #[cfg(feature = "canonical-edge-paint")]
    node_id: FlowchartDocumentId<'a>,
    #[cfg(feature = "canonical-edge-paint")]
    fill_opacity: f64,
    #[cfg(feature = "canonical-edge-paint")]
    next_part: Cell<usize>,
    #[cfg(not(feature = "canonical-edge-paint"))]
    unavailable: std::convert::Infallible,
    #[cfg(not(feature = "canonical-edge-paint"))]
    lifetime: std::marker::PhantomData<&'a ()>,
}

#[cfg(feature = "canonical-edge-paint")]
impl<'a> RoughBacking<'a> {
    pub(crate) fn new(node_id: FlowchartDocumentId<'a>, fill_opacity: f64) -> Self {
        Self {
            node_id,
            fill_opacity,
            next_part: Cell::new(0),
        }
    }
}

pub(crate) fn circle_outline(radius: f64) -> String {
    use kurbo::Shape as _;

    kurbo::Circle::new((0.0, 0.0), radius)
        .to_path(0.05)
        .to_svg()
}

/// Keeps the group's opacity off children that need their own inline paint.
pub fn grouped_shape_child_style(style: &str) -> Cow<'_, str> {
    let mut grouped_opacity = false;
    let mut child_style = String::new();
    visit_parsed_style_declarations(style, |decl| {
        if decl.property() == "opacity" {
            grouped_opacity = true;
        } else {
            if !child_style.is_empty() {
                child_style.push(';');
            }
            let _ = write!(
                child_style,
                "{}:{}",
                decl.property_css(),
                decl.source_value()
            );
        }
    });
    if !grouped_opacity {
        return Cow::Borrowed(style);
    }
    // In SVG label mode a classDef can also select the child primitive directly.
    if !child_style.is_empty() {
        child_style.push(';');
    }
    child_style.push_str("opacity:1 !important");
    Cow::Owned(child_style)
}

pub(crate) fn write_hand_drawn_hachure(
    out: &mut impl SvgOutput,
    outline: &str,
    hatch: &str,
    width: f64,
    colors: (&str, &str),
    backing: Option<&RoughBacking<'_>>,
) {
    #[cfg(feature = "canonical-edge-paint")]
    if let Some(backing) = backing {
        write_backed_hachure(out, outline, hatch, width, colors, backing);
        return;
    }
    #[cfg(not(feature = "canonical-edge-paint"))]
    if let Some(backing) = backing {
        match backing.unavailable {}
    }
    #[cfg(not(feature = "canonical-edge-paint"))]
    let _ = outline;
    let _ = write!(
        out,
        r#"<path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0"/>"#,
        escape_attr(hatch),
        escape_attr(colors.0),
        fmt(width),
    );
}

#[cfg(feature = "canonical-edge-paint")]
fn write_backed_hachure(
    out: &mut impl SvgOutput,
    outline: &str,
    hatch: &str,
    width: f64,
    (fill_color, stroke_color): (&str, &str),
    backing: &RoughBacking<'_>,
) {
    let fill = escape_attr(fill_color);
    let opacity = fmt(backing.fill_opacity);
    let outline = escape_attr(outline);
    let alpha = merman_model::css_color::parse(fill_color.trim()).map_or(0.0, |color| {
        f64::from(color.rgba.to_rgba8()[3]) / f64::from(u8::MAX)
    });
    let hatch_opacity = 0.15 * backing.fill_opacity * alpha;
    let visible_hatch = hatch_opacity > 0.0 && !hatch.is_empty();
    let part = backing.next_part.get();
    let id = backing.node_id;
    if visible_hatch {
        backing.next_part.set(part + 1);
        let _ = write!(
            out,
            r#"<defs><clipPath id="{id}-rough-fill-{part}"><path d="{outline}"/></clipPath></defs>"#,
        );
    }
    // Keep the solid fill over any connectors behind the shape. Clip only the hatch ink.
    let _ = write!(
        out,
        r#"<path class="merman-rough-backing" d="{outline}" fill="{fill}" stroke="none" style="fill:{fill} !important;fill-opacity:{opacity} !important;stroke:none !important"/>"#,
    );
    if visible_hatch {
        let stroke = escape_attr(stroke_color);
        let _ = write!(
            out,
            r#"<path d="{}" fill="none" stroke="{stroke}" stroke-width="{}" stroke-dasharray="0 0" clip-path="url(#{id}-rough-fill-{part})" style="fill:none !important;stroke:{stroke} !important;stroke-opacity:{} !important"/>"#,
            escape_attr(hatch),
            fmt(width),
            fmt(hatch_opacity),
        );
    }
}
