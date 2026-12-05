use merman_theme_contract::v2::MarkerStyle;

use crate::Bounds;
#[cfg(feature = "theme-svg")]
use crate::Result;
#[cfg(feature = "theme-svg")]
use crate::number_format::canonical_number as number;
use crate::route_types::Marker;
#[cfg(feature = "theme-svg")]
use crate::svg_output::SvgOutput;
#[cfg(feature = "theme-svg")]
use crate::xml::escape_attr_display;

#[cfg(feature = "lean-paint-scene")]
use crate::paint_scene::ScenePathCommand;

#[derive(Clone, Copy, Debug)]
struct ArrowShape {
    vertices: &'static [[f64; 2]],
    path: &'static str,
    #[cfg(feature = "lean-paint-scene")]
    commands: &'static [ScenePathCommand],
}

#[derive(Clone, Copy, Debug)]
enum MarkerGlyph {
    Arrow(ArrowShape),
    Contains,
}

const GLYPH_SIZE: f64 = 10.0;
const GLYPH_CENTER: f64 = GLYPH_SIZE / 2.0;
const CONTAINS_RADIUS: f64 = 4.5;

impl MarkerGlyph {
    fn reference_x(self) -> f64 {
        match self {
            Self::Arrow(_) => GLYPH_SIZE,
            Self::Contains => GLYPH_CENTER + CONTAINS_RADIUS,
        }
    }

    #[cfg(feature = "theme-svg")]
    fn path(self) -> &'static str {
        match self {
            Self::Arrow(arrow) => arrow.path,
            Self::Contains => "M9.5 5A4.5 4.5 0 1 0 .5 5A4.5 4.5 0 1 0 9.5 5ZM.5 5H9.5M5 .5V9.5",
        }
    }

    #[cfg(feature = "lean-paint-scene")]
    fn commands(self) -> &'static [ScenePathCommand] {
        use ScenePathCommand::{ArcTo, Close, LineTo, MoveTo};

        const CONTAINS: &[ScenePathCommand] = &[
            MoveTo([9.5, 5.0]),
            ArcTo {
                x_axis_rotation_deg: 0.0,
                radii: [CONTAINS_RADIUS; 2],
                large_arc: true,
                clockwise: false,
                end: [0.5, 5.0],
            },
            ArcTo {
                x_axis_rotation_deg: 0.0,
                radii: [CONTAINS_RADIUS; 2],
                large_arc: true,
                clockwise: false,
                end: [9.5, 5.0],
            },
            Close,
            MoveTo([0.5, 5.0]),
            LineTo([9.5, 5.0]),
            MoveTo([5.0, 0.5]),
            LineTo([5.0, 9.5]),
        ];

        match self {
            Self::Arrow(arrow) => arrow.commands,
            Self::Contains => CONTAINS,
        }
    }
}

macro_rules! arrow_shape {
    ([$start_x:literal, $start_y:literal] $(, [$x:literal, $y:literal])+ $(; $end:literal => $close:ident)?) => {
        ArrowShape {
            vertices: &[[ $start_x as f64, $start_y as f64], $([$x as f64, $y as f64],)+],
            path: concat!("M", $start_x, " ", $start_y, $("L", $x, " ", $y,)+ $($end,)?),
            #[cfg(feature = "lean-paint-scene")]
            commands: &[
                ScenePathCommand::MoveTo([$start_x as f64, $start_y as f64]),
                $(ScenePathCommand::LineTo([$x as f64, $y as f64]),)+
                $(ScenePathCommand::$close,)?
            ],
        }
    };
}

fn arrow_shape(style: MarkerStyle) -> Option<ArrowShape> {
    match style {
        MarkerStyle::Stealth => Some(arrow_shape!([0, 1], [10, 5], [0, 9], [2.5, 5]; "Z" => Close)),
        MarkerStyle::Filled => Some(arrow_shape!([0, 0.75], [10, 5], [0, 9.25]; "Z" => Close)),
        MarkerStyle::Open => Some(arrow_shape!([1, 1], [10, 5], [1, 9])),
        MarkerStyle::Classic => None,
    }
}

/// An end-facing arrowhead in a 10 by 10 view box. A start marker mirrors it horizontally.
pub fn arrow_path(style: MarkerStyle) -> Option<&'static str> {
    arrow_shape(style).map(|shape| shape.path)
}

/// The open arrow meets the node at its tip, at the edge of the scaled view box.
pub fn open_arrow_ref_x(start: bool, viewbox_width: f64) -> f64 {
    if start { 0.0 } else { viewbox_width }
}

/// Typed commands for the same end-facing arrowhead.
#[cfg(feature = "lean-paint-scene")]
pub fn arrow_commands(style: MarkerStyle) -> Option<&'static [ScenePathCommand]> {
    arrow_shape(style).map(|shape| shape.commands)
}

/// Native arrow geometry shared by the layout, Full SVG, and compact SVG producers.
/// Values passed to layout and viewports are in drawing units. The glyph uses a 10-unit square.
#[derive(Clone, Copy, Debug)]
pub struct CanonicalMarkerSpec {
    glyph: MarkerGlyph,
    size: f64,
    scale: f64,
    stroke_radius: Option<f64>,
}

/// An arrow positioned at a contour contact, independent of the shaft's SVG clip.
#[derive(Clone, Copy, Debug)]
pub struct PositionedMarker {
    spec: CanonicalMarkerSpec,
    reference: [f64; 2],
    direction: [f64; 2],
}

/// An optional contrast underlay. Its outer tip shares the ordinary marker's contact.
#[derive(Clone, Copy, Debug)]
pub struct MarkerCasing {
    marker: CanonicalMarkerSpec,
    setback: f64,
    radius: f64,
}

impl CanonicalMarkerSpec {
    pub fn new(style: MarkerStyle, size: f64, connector_width: f64) -> Option<Self> {
        Self::from_glyph(
            MarkerGlyph::Arrow(arrow_shape(style)?),
            size,
            (style == MarkerStyle::Open).then_some(connector_width),
        )
    }

    /// A circle containing a cross is used for Requirement composition.
    pub fn contains(size: f64, connector_width: f64) -> Option<Self> {
        Self::from_glyph(MarkerGlyph::Contains, size, Some(connector_width))
    }

    fn from_glyph(glyph: MarkerGlyph, size: f64, stroke_width: Option<f64>) -> Option<Self> {
        if !size.is_finite() || stroke_width.is_some_and(|width| !width.is_finite() || width < 0.0)
        {
            return None;
        }
        let size = crate::number_format::canonicalize_number(size);
        let scale = size / GLYPH_SIZE;
        if scale <= 0.0 {
            return None;
        }
        let spec = Self {
            glyph,
            size,
            scale,
            stroke_radius: stroke_width.map(|width| width / 2.0),
        };
        let routing = spec.routing();
        (spec.svg_stroke_width().is_finite()
            && routing.depth.is_finite()
            && (routing.trim + routing.depth).is_finite()
            && routing.width.is_finite())
        .then_some(spec)
    }

    fn svg_stroke_width(self) -> f64 {
        (self.stroke_radius.unwrap_or(0.0) / self.scale) * 2.0
    }

    fn arrow_offsets(self, arrow: ArrowShape) -> impl Iterator<Item = [f64; 2]> {
        arrow.vertices.iter().map(move |[x, y]| {
            [
                (x - GLYPH_SIZE) * self.scale,
                (y - GLYPH_CENTER) * self.scale,
            ]
        })
    }

    pub fn casing(self, width: f64) -> Option<MarkerCasing> {
        let radius = width / 2.0;
        let setback = radius - self.stroke_radius.unwrap_or(0.0);
        let routing = self.routing();
        (radius.is_finite()
            && setback > 0.0
            && (width / self.scale).is_finite()
            && (setback / self.scale).is_finite()
            && (routing.trim + routing.depth + 2.0 * setback).is_finite()
            && (routing.width + 2.0 * setback).is_finite())
        .then_some(MarkerCasing {
            marker: self,
            setback,
            radius,
        })
    }

    pub fn routing(self) -> Marker {
        let [depth, half_width] = match self.glyph {
            MarkerGlyph::Arrow(arrow) => self
                .arrow_offsets(arrow)
                .fold([0.0_f64; 2], |[depth, width], [x, y]| {
                    [depth.max(-x), width.max(y.abs())]
                }),
            MarkerGlyph::Contains => {
                let radius = CONTAINS_RADIUS * self.scale;
                [2.0 * radius, radius]
            }
        };
        let stroke_radius = self.stroke_radius.unwrap_or(0.0);
        Marker {
            trim: stroke_radius,
            depth: depth + stroke_radius,
            width: 2.0 * (half_width + stroke_radius),
        }
    }

    /// Orientation-independent ink bound for a marker whose shaft tangent is unavailable.
    pub fn rotation_radius(self) -> f64 {
        let reach = match self.glyph {
            MarkerGlyph::Arrow(arrow) => self
                .arrow_offsets(arrow)
                .map(|[x, y]| x.hypot(y))
                .fold(0.0, f64::max),
            MarkerGlyph::Contains => 2.0 * CONTAINS_RADIUS * self.scale,
        };
        reach + self.stroke_radius.unwrap_or(0.0)
    }

    /// Place the visible tip at `contact`, with the shaft approaching from `lead`.
    pub fn at_contact(self, contact: [f64; 2], lead: [f64; 2]) -> Option<PositionedMarker> {
        self.position(contact, lead, self.stroke_radius.unwrap_or(0.0))
    }

    /// Use a shaft endpoint already trimmed by the router.
    pub fn at_reference(self, reference: [f64; 2], lead: [f64; 2]) -> Option<PositionedMarker> {
        self.position(reference, lead, 0.0)
    }

    fn position(self, at: [f64; 2], lead: [f64; 2], trim: f64) -> Option<PositionedMarker> {
        let [dx, dy] = [at[0] - lead[0], at[1] - lead[1]];
        let length = dx.hypot(dy);
        if !length.is_finite() || length <= 0.0 {
            return None;
        }
        let direction = [dx / length, dy / length];
        let effective_trim = trim.min(length);
        let reference = [
            at[0] - direction[0] * effective_trim,
            at[1] - direction[1] * effective_trim,
        ];
        if !reference.into_iter().all(f64::is_finite) {
            return None;
        }
        Some(PositionedMarker {
            spec: self,
            reference,
            direction,
        })
    }

    /// Exact ink AABB at the positioned shaft endpoint and the resolved direction of the tip.
    /// A round-joined chevron is the union of its two line strokes and disks at the vertices.
    pub fn bounds(self, reference: [f64; 2], direction: [f64; 2]) -> Option<Bounds> {
        let [dx, dy] = direction;
        let len = dx.hypot(dy);
        if !len.is_finite() || len <= 0.0 || !reference.into_iter().all(f64::is_finite) {
            return None;
        }
        let (u, v) = (dx / len, dy / len);
        let mut bounds = match self.glyph {
            MarkerGlyph::Arrow(arrow) => Bounds::from_points(
                self.arrow_offsets(arrow)
                    .map(|[x, y]| (reference[0] + x * u - y * v, reference[1] + x * v + y * u)),
            )?,
            MarkerGlyph::Contains => {
                let radius = CONTAINS_RADIUS * self.scale;
                let center_x = reference[0] - radius * u;
                let center_y = reference[1] - radius * v;
                Bounds {
                    min_x: center_x - radius,
                    min_y: center_y - radius,
                    max_x: center_x + radius,
                    max_y: center_y + radius,
                }
            }
        };
        let outset = self.stroke_radius.unwrap_or(0.0);
        bounds.min_x -= outset;
        bounds.max_x += outset;
        bounds.min_y -= outset;
        bounds.max_y += outset;
        bounds
            .corner_points()
            .into_iter()
            .all(|(x, y)| x.is_finite() && y.is_finite())
            .then_some(bounds)
    }

    /// SVG resolves the reversed start orientation from the same shape and reference point.
    #[cfg(feature = "theme-svg")]
    pub fn write_definition(
        self,
        out: &mut dyn SvgOutput,
        id: impl std::fmt::Display,
        ink: &str,
    ) -> Result<()> {
        self.write_definition_layers(out, &id, ink, MarkerLayer::None)
    }

    /// Keep the end of a dashed connector solid immediately behind the open chevron.
    #[doc(hidden)]
    #[cfg(feature = "theme-svg")]
    pub fn write_definition_with_solid_stem(
        self,
        out: &mut dyn SvgOutput,
        id: impl std::fmt::Display,
        ink: &str,
        back: f64,
    ) -> Result<()> {
        self.write_definition_layers(out, &id, ink, MarkerLayer::SolidStem(back))
    }

    #[inline(never)]
    #[cfg(feature = "theme-svg")]
    fn write_definition_layers(
        self,
        out: &mut dyn SvgOutput,
        id: &dyn std::fmt::Display,
        ink: &str,
        layer: MarkerLayer<'_>,
    ) -> Result<()> {
        let _ = write!(out, r#"<marker id="{}""#, escape_attr_display(id));
        self.write_viewport(out, matches!(layer, MarkerLayer::Casing(..)));
        match layer {
            MarkerLayer::None => {}
            MarkerLayer::Casing(casing, color) => {
                let _ = write!(
                    out,
                    r#"<path d="{}" transform="translate({})" fill="none" stroke="{}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round"/>"#,
                    self.glyph.path(),
                    number(-casing.setback / self.scale),
                    escape_attr_display(color),
                    number((casing.radius / self.scale) * 2.0),
                );
            }
            MarkerLayer::SolidStem(back) => {
                if let Some(radius) = self.stroke_radius {
                    let x = |setback| number(self.glyph.reference_x() - setback / self.scale);
                    let _ = write!(
                        out,
                        r#"<path d="M{} 5H{}" fill="none" stroke="{}" stroke-width="{}" stroke-linecap="butt" stroke-dasharray="none"/>"#,
                        x(back),
                        x(radius),
                        escape_attr_display(ink),
                        number(self.svg_stroke_width()),
                    );
                }
            }
        }
        let _ = write!(out, r#"<path d="{}""#, self.glyph.path(),);
        if self.stroke_radius.is_some() {
            let _ = write!(
                out,
                r#" fill="none" stroke="{}" stroke-width="{}" stroke-linecap="round" stroke-linejoin="round""#,
                escape_attr_display(ink),
                number(self.svg_stroke_width())
            );
        } else {
            let _ = write!(out, r#" fill="{}" stroke="none""#, escape_attr_display(ink));
        }
        out.push_str("/></marker>");
        out.checkpoint()
    }

    #[cfg(feature = "theme-svg")]
    fn write_viewport(self, out: &mut (impl std::fmt::Write + ?Sized), has_casing: bool) {
        let size = number(self.size);
        let overflow = if self.stroke_radius.is_some() || has_casing {
            r#" overflow="visible""#
        } else {
            ""
        };
        let _ = write!(
            out,
            r#" markerUnits="userSpaceOnUse" markerWidth="{size}" markerHeight="{size}" viewBox="0 0 10 10" refX="{}" refY="5" orient="auto-start-reverse"{overflow}>"#,
            number(self.glyph.reference_x()),
        );
    }

    /// Write the geometry of a marker whose fill or stroke inherits from an owning stylesheet.
    /// The caller supplies the opening tag and may add an explicit ink to the open path tag.
    #[cfg(feature = "theme-svg")]
    pub fn write_inherited_shape(self, out: &mut impl std::fmt::Write) {
        self.write_viewport(out, false);
        let _ = write!(
            out,
            r#"<path d="{}" class="arrowMarkerPath""#,
            self.glyph.path()
        );
        if self.stroke_radius.is_some() {
            let _ = write!(
                out,
                r#" style="fill:none;stroke-width:{};stroke-linecap:round;stroke-linejoin:round;stroke-dasharray:none""#,
                number(self.svg_stroke_width()),
            );
        } else {
            let _ = out.write_str(r#" style="stroke:none""#);
        }
    }

    #[cfg(feature = "lean-paint-scene")]
    pub fn compact(
        self,
        color: crate::paint_scene::SceneColor,
    ) -> crate::paint_scene::SceneMarker<'static> {
        use crate::paint_scene::{
            SceneBox, SceneMarker, SceneMarkerOrient, SceneMarkerUnits, ScenePaint, SceneStroke,
        };

        SceneMarker {
            view_box: Some(SceneBox {
                x: 0.0,
                y: 0.0,
                width: 10.0,
                height: 10.0,
            }),
            reference: [self.glyph.reference_x(), GLYPH_CENTER],
            width: self.size,
            height: self.size,
            units: SceneMarkerUnits::UserSpaceOnUse,
            orient: SceneMarkerOrient::AutoStartReverse,
            round_stroke: self.stroke_radius.is_some(),
            extra_parts: &[],
            overflow_visible: None,
            commands: self.glyph.commands(),
            paint: ScenePaint {
                fill: self.stroke_radius.is_none().then_some(color),
                stroke: self
                    .stroke_radius
                    .map(|_| SceneStroke::new(color, self.svg_stroke_width())),
            },
        }
    }
}

impl PositionedMarker {
    pub fn bounds(self) -> Option<Bounds> {
        self.spec.bounds(self.reference, self.direction)
    }

    /// An unpainted segment supplies the marker's orientation outside the shaft's clip.
    #[cfg(feature = "theme-svg")]
    pub fn write_reference(
        self,
        out: &mut impl SvgOutput,
        url: impl std::fmt::Display,
    ) -> Result<()> {
        let [x, y] = self.reference;
        let [dx, dy] = self.direction;
        // Keep the carrier segment long enough to survive canonical number rounding without collapsing.
        let carrier = self.spec.size.max(1e-3);
        let _ = write!(
            out,
            r#"<path d="M{} {}L{} {}" fill="none" stroke="none" marker-end="{}"/>"#,
            number(x - dx * carrier),
            number(y - dy * carrier),
            number(x),
            number(y),
            escape_attr_display(url),
        );
        out.checkpoint()
    }
}

impl MarkerCasing {
    pub fn routing(self) -> Marker {
        let mut routing = self.marker.routing();
        routing.depth += 2.0 * self.setback;
        routing.width += 2.0 * self.setback;
        routing
    }

    pub fn bounds(self, reference: [f64; 2], direction: [f64; 2]) -> Option<Bounds> {
        let [dx, dy] = direction;
        let length = dx.hypot(dy);
        if !length.is_finite() || length <= 0.0 {
            return None;
        }
        let reference = [
            reference[0] - (dx / length) * self.setback,
            reference[1] - (dy / length) * self.setback,
        ];
        CanonicalMarkerSpec {
            stroke_radius: Some(self.radius),
            ..self.marker
        }
        .bounds(reference, direction)
    }

    #[cfg(feature = "theme-svg")]
    pub fn write_definition(
        self,
        out: &mut dyn SvgOutput,
        id: impl std::fmt::Display,
        ink: &str,
        casing: &str,
    ) -> Result<()> {
        self.marker
            .write_definition_layers(out, &id, ink, MarkerLayer::Casing(self, casing))
    }
}

#[cfg(feature = "theme-svg")]
enum MarkerLayer<'a> {
    None,
    Casing(MarkerCasing, &'a str),
    SolidStem(f64),
}

#[cfg(all(test, feature = "theme-svg"))]
mod tests {
    use super::*;

    #[test]
    fn open_chevron_meets_the_contour_in_either_orientation() {
        for width in 1..=6 {
            let width = f64::from(width);
            let spec = CanonicalMarkerSpec::new(MarkerStyle::Open, 10.0, width).unwrap();
            let marker = spec.routing();
            assert_eq!(marker.trim, width / 2.0);
            assert_eq!(marker.trim + marker.depth, 9.0 + width);
            assert_eq!(marker.width, 8.0 + width);
            let incoming = spec.bounds([20.0 - marker.trim, 40.0], [1.0, 0.0]).unwrap();
            let outgoing = spec
                .bounds([20.0 + marker.trim, 40.0], [-1.0, 0.0])
                .unwrap();
            assert_eq!(incoming.max_x, 20.0);
            assert_eq!(outgoing.min_x, 20.0);
            assert_eq!(incoming.min_y, outgoing.min_y);
            assert_eq!(incoming.max_y - incoming.min_y, marker.width);
            let diagonal = spec.bounds([0.0, 0.0], [1.0, 1.0]).unwrap();
            let at_contact = width / (2.0_f64 * 2.0_f64.sqrt());
            assert!(diagonal.max_x >= at_contact && diagonal.max_y >= at_contact);
            assert_eq!(diagonal.max_x, diagonal.max_y);
        }
    }

    #[test]
    fn native_marker_def_uses_drawing_scale_for_the_open_stroke() {
        let spec = CanonicalMarkerSpec::new(MarkerStyle::Open, 12.0, 3.0).unwrap();
        let mut out = String::new();
        spec.write_definition(&mut out, "wire&mark", "#abc")
            .unwrap();
        for attr in [
            r#"id="wire&amp;mark""#,
            r#"stroke-width="2.5""#,
            r#"overflow="visible""#,
            r#"stroke-linecap="round""#,
            r#"stroke-linejoin="round""#,
        ] {
            assert!(out.contains(attr), "missing {attr} in {out}");
        }
    }

    #[test]
    fn a_contrast_casing_preserves_the_open_marker_contact() {
        let spec = CanonicalMarkerSpec::new(MarkerStyle::Open, 10.0, 3.0).unwrap();
        let casing = spec.casing(5.0).unwrap();
        assert_eq!(casing.routing().trim, spec.routing().trim);
        let reference = [20.0 - casing.routing().trim, 40.0];
        let bounds = casing.bounds(reference, [1.0, 0.0]).unwrap();
        assert_eq!(bounds.max_x, 20.0);
        assert_eq!(bounds.max_y - bounds.min_y, casing.routing().width);
        let bounds = casing
            .bounds([20.0 + casing.routing().trim, 40.0], [-1.0, 0.0])
            .unwrap();
        assert_eq!(bounds.min_x, 20.0);
        let mut out = String::new();
        casing
            .write_definition(&mut out, "edge", "white", "black")
            .unwrap();
        assert!(
            out.contains(
                r#"transform="translate(-1)" fill="none" stroke="black" stroke-width="5""#
            )
        );
        assert!(out.contains(r#"fill="none" stroke="white" stroke-width="3""#));
    }

    #[test]
    fn contains_uses_the_whole_rotated_circle_footprint() {
        let spec = CanonicalMarkerSpec::contains(20.0, 6.0).unwrap();
        let marker = spec.routing();
        assert_eq!((marker.trim, marker.depth, marker.width), (3.0, 21.0, 24.0));
        let bounds = spec.bounds([10.0, 20.0], [-1.0, 0.0]).unwrap();
        assert_eq!((bounds.min_x, bounds.max_x), (7.0, 31.0));
        let rotated = spec.bounds([10.0, 20.0], [1.0, 1.0]).unwrap();
        assert_eq!(rotated.max_x - rotated.min_x, 24.0);
        assert_eq!(rotated.max_y - rotated.min_y, 24.0);
    }

    #[test]
    fn short_shaft_clamps_trim_and_tiny_carrier_keeps_orientation() {
        let spec = CanonicalMarkerSpec::new(MarkerStyle::Open, 10.0, 6.0).unwrap();
        let placed = spec.at_contact([10.0, 0.0], [9.0, 0.0]).unwrap();
        assert_eq!(placed.reference, [9.0, 0.0]);

        let tiny = CanonicalMarkerSpec::new(MarkerStyle::Filled, 1.2e-6, 0.0).unwrap();
        let placed = tiny.at_contact([10.0, 10.0], [9.0, 9.0]).unwrap();
        let mut out = String::new();
        placed.write_reference(&mut out, "url(#m)").unwrap();
        assert!(!out.contains(r#"d="M10 10L10 10""#), "{out}");
    }
}
