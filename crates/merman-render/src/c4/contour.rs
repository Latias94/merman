use crate::c4::{C4_FRAMED_FRAME_WIDTH, C4Look, C4NodeShape, C4PersonOutline, c4_cap_radius};
use crate::graph_layout::ir::{Side, Size};
use merman_render_core::graph_layout::contour::{Outline, ShapePortProfile};

const CAP_PORT_FRACTION: f64 = 0.8;

/// The solved box surrounds the actual outline. The final value is the horizontal offset
/// of its center relative to the C4 shape's paint origin.
pub(crate) fn c4_shape(
    kind: C4NodeShape,
    look: C4Look,
    size: Size,
    radius: f64,
) -> (ShapePortProfile, Size, f64) {
    let width = size.width.max(1.0);
    let height = size.height.max(1.0);
    let (profile, width, height, dx) = match kind {
        C4NodeShape::Rounded => (
            ShapePortProfile::rounded_rectangle(width, height, radius, radius),
            width,
            height,
            0.0,
        ),
        C4NodeShape::Framed if look.is_hand_drawn() => (
            ShapePortProfile::rounded_rectangle(width, height, radius, radius),
            width,
            height,
            0.0,
        ),
        C4NodeShape::Framed => (
            ShapePortProfile::new(
                Outline::rect(width, height, 0.0, 0.0),
                width - 2.0 * C4_FRAMED_FRAME_WIDTH,
                height - 2.0 * C4_FRAMED_FRAME_WIDTH,
            ),
            width,
            height,
            -C4_FRAMED_FRAME_WIDTH,
        ),
        C4NodeShape::Cylinder => {
            let cap = c4_cap_radius(width);
            let height = (height - 2.0 * cap).max(1.0) + 2.0 * cap;
            // Several ports can use the same elliptical cap at distinct cross positions.
            let profile = ShapePortProfile::rounded_rectangle(width, height, width / 2.0, cap)
                .with_port_span(Side::Top, width * CAP_PORT_FRACTION);
            (profile, width, height, 0.0)
        }
        C4NodeShape::HorizontalCylinder => {
            let cap = c4_cap_radius(height);
            let width = width + 2.0 * cap;
            let profile = ShapePortProfile::rounded_rectangle(width, height, cap, height / 2.0)
                .with_port_span(Side::Left, height * CAP_PORT_FRACTION);
            (profile, width, height, 0.0)
        }
        C4NodeShape::Person => {
            let person = C4PersonOutline::new(width, height);
            let body_y = person.body_top + person.body_height / 2.0;
            let height =
                person.body_top + person.body_height - (person.head_y - person.head_radius);
            let profile = ShapePortProfile::new(
                Outline::Parts(vec![
                    Outline::rect_at(
                        (0.0, person.head_y),
                        2.0 * person.head_radius,
                        2.0 * person.head_radius,
                        person.head_radius,
                        person.head_radius,
                    ),
                    Outline::rect_at(
                        (0.0, body_y),
                        width,
                        person.body_height,
                        person.body_radius,
                        person.body_radius,
                    ),
                ]),
                1.5 * person.head_radius,
                person.body_height - 2.0 * person.body_radius,
            )
            .with_anchor_y(body_y + height / 2.0);
            (profile, width, height, 0.0)
        }
    };
    (profile, Size { width, height }, dx)
}

/// Converts requested usable spans into paint dimensions, retaining the measured content box.
pub(crate) fn c4_shape_for_ports(
    kind: C4NodeShape,
    look: C4Look,
    size: Size,
    radius: f64,
    spans: Size,
) -> (Size, ShapePortProfile, Size, f64) {
    let grow_flat = |extent: f64, span: f64, inset: f64| {
        if span > (extent - inset * 2.0).max(0.0) {
            (span + inset * 2.0).next_up()
        } else {
            extent
        }
    };
    let (width, height) = match kind {
        C4NodeShape::Rounded | C4NodeShape::Framed => {
            let inset = if kind == C4NodeShape::Framed && !look.is_hand_drawn() {
                C4_FRAMED_FRAME_WIDTH
            } else {
                radius
            };
            (
                grow_flat(size.width, spans.width, inset),
                grow_flat(size.height, spans.height, inset),
            )
        }
        C4NodeShape::Cylinder => {
            let width = size.width.max((spans.width / CAP_PORT_FRACTION).next_up());
            let old_body = (size.height - 2.0 * c4_cap_radius(size.width)).max(1.0);
            let height = grow_flat(
                size.height,
                old_body.max(spans.height),
                c4_cap_radius(width),
            );
            (width, height)
        }
        C4NodeShape::HorizontalCylinder => (
            grow_flat(size.width, spans.width, 0.0),
            size.height
                .max((spans.height / CAP_PORT_FRACTION).next_up()),
        ),
        C4NodeShape::Person => {
            let [width, height] = C4PersonOutline::size_for_body_ports(
                size.width,
                size.height,
                spans.width,
                spans.height,
            );
            (width, height)
        }
    };
    let paint = Size { width, height };
    let (mut profile, bounds, dx) = c4_shape(kind, look, paint, radius);
    if kind == C4NodeShape::Person && spans.width > profile.port_span(Side::Top) {
        // The widened torso admits additional contacts outside the head's projection.
        profile = profile.with_port_span(Side::Top, spans.width);
    }
    (paint, profile, bounds, dx)
}
