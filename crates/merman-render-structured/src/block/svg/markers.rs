use std::collections::BTreeSet;

use kurbo::{BezPath, ParamCurve, PathSeg, Point, Rect, Vec2};
use merman_model::families::block::BlockEdgeThickness;
use merman_render_core::{
    LayoutPoint, Result,
    svg_css::SvgId,
    svg_edge_parity::markers::{self, BaseEdgeMarkerKind},
    svg_output::SvgOutput,
    theme_svg::marker::{CanonicalMarkerSpec, MarkerCasing},
};
use merman_theme_contract::v2::Color;

use super::super::BlockEdgeMarkerTheme;

pub(super) const CASING_OUTSET: f64 = 1.0;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct BlockMarkerInk {
    color: [u8; 3],
    outline: Option<[u8; 3]>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct BlockMarkerReference {
    kind: BaseEdgeMarkerKind,
    thick_point: bool,
    ink: Option<BlockMarkerInk>,
}

impl BlockMarkerReference {
    pub(super) fn new(
        kind: BaseEdgeMarkerKind,
        thickness: BlockEdgeThickness,
        theme: BlockEdgeMarkerTheme,
    ) -> Self {
        let thick_point = thickness == BlockEdgeThickness::Thick
            && matches!(
                kind,
                BaseEdgeMarkerKind::PointStart | BaseEdgeMarkerKind::PointEnd
            )
            && theme.uses_thick_point();
        Self {
            kind,
            thick_point,
            ink: None,
        }
    }

    pub(super) fn with_ink(self, color: Color, outline: Option<Color>) -> Self {
        // The classic cross has no filled center for a second ink.
        if self.kind.cross() && outline.is_some() {
            return self;
        }
        let rgb = |color: Color| {
            let [red, green, blue, _] = color.channels();
            [red, green, blue]
        };
        Self {
            ink: Some(BlockMarkerInk {
                color: rgb(color),
                outline: outline.map(rgb),
            }),
            ..self
        }
    }

    fn casing(self, spec: CanonicalMarkerSpec) -> Option<MarkerCasing> {
        self.ink.and_then(|ink| ink.outline)?;
        contrast_casing(spec)
    }

    pub(super) fn spec(self, theme: BlockEdgeMarkerTheme) -> Option<CanonicalMarkerSpec> {
        let thickness = if self.thick_point {
            BlockEdgeThickness::Thick
        } else {
            BlockEdgeThickness::Normal
        };
        theme.spec(self.kind, thickness)
    }

    pub(super) fn legacy_bounds(self, point: &LayoutPoint) -> Option<Rect> {
        let radius = legacy_marker_extent_radius(self.kind)?;
        Some(Rect::new(
            point.x - radius,
            point.y - radius,
            point.x + radius,
            point.y + radius,
        ))
    }

    pub(super) fn bounds(self, spec: CanonicalMarkerSpec, contact: (Point, Vec2)) -> Option<Rect> {
        canonical_bounds(spec, self.casing(spec), contact)
    }
}

impl std::fmt::Display for BlockMarkerReference {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(self.kind.suffix())?;
        if self.thick_point {
            out.write_str("-thick")?;
        }
        if let Some(ink) = self.ink {
            let [r, g, b] = ink.color;
            write!(out, "-ink-{r:02X}{g:02X}{b:02X}")?;
            if let Some([r, g, b]) = ink.outline {
                write!(out, "-{r:02X}{g:02X}{b:02X}")?;
            }
        }
        Ok(())
    }
}

pub(super) fn contrast_casing(spec: CanonicalMarkerSpec) -> Option<MarkerCasing> {
    spec.casing(2.0 * (spec.routing().trim + CASING_OUTSET))
}

pub(super) fn canonical_bounds(
    spec: CanonicalMarkerSpec,
    casing: Option<MarkerCasing>,
    (point, direction): (Point, Vec2),
) -> Option<Rect> {
    let reference = [point.x, point.y];
    let direction = [direction.x, direction.y];
    let rect = |b: merman_render_core::Bounds| Rect::new(b.min_x, b.min_y, b.max_x, b.max_y);
    let bounds = spec.bounds(reference, direction).map(rect)?;
    Some(
        casing
            .and_then(|casing| casing.bounds(reference, direction))
            .map_or(bounds, |casing| bounds.union(rect(casing))),
    )
}

pub(super) fn write_marker_references(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    markers: [Option<BlockMarkerReference>; 2],
    used: &mut Option<BTreeSet<BlockMarkerReference>>,
) {
    for (position, marker) in ["start", "end"].into_iter().zip(markers) {
        if let Some(marker) = marker {
            let _ = write!(
                out,
                r#" marker-{position}="url(#{diagram_id}_block-{marker})""#,
            );
            if let Some(used) = used {
                used.insert(marker);
            }
        }
    }
}

pub(super) fn write_marker_definitions(
    out: &mut impl SvgOutput,
    diagram_id: SvgId<'_>,
    used: BTreeSet<BlockMarkerReference>,
    theme: BlockEdgeMarkerTheme,
    default_ink: &str,
    native: bool,
) -> Result<()> {
    if used.is_empty() {
        return Ok(());
    }
    out.push_str("<defs>");
    for marker in used {
        let hex = |[r, g, b]: [u8; 3]| Color::rgb(r, g, b).to_string();
        let color = marker.ink.map(|ink| hex(ink.color));
        let outline = marker.ink.and_then(|ink| ink.outline).map(hex);
        if let Some(spec) = marker.spec(theme) {
            let id = format_args!("{diagram_id}_block-{marker}");
            let ink = color.as_deref().unwrap_or(default_ink);
            if let Some((casing, outline)) = marker.casing(spec).zip(outline.as_deref()) {
                casing.write_definition(out, id, ink, outline)?;
            } else {
                spec.write_definition(out, id, ink)?;
            }
        } else {
            let mut fragment = String::new();
            let style = match color.as_deref() {
                Some(ink) => {
                    let fill = if marker.kind.cross() { "none" } else { ink };
                    let stroke = outline.as_deref().unwrap_or(ink);
                    std::borrow::Cow::Owned(format!("fill:{fill};stroke:{stroke};"))
                }
                None if native && marker.kind.cross() => "fill:none;".into(),
                None => "".into(),
            };
            let suffix = if color.is_some() {
                std::borrow::Cow::Owned(marker.to_string())
            } else {
                std::borrow::Cow::Borrowed(marker.kind.suffix())
            };
            markers::push_base_edge_marker(
                &mut fragment,
                diagram_id,
                "block",
                marker.kind,
                &suffix,
                &style,
            );
            out.push_str(&fragment);
            out.checkpoint()?;
        }
    }
    out.push_str("</defs>");
    out.checkpoint()
}

/// The directions point from the painted shaft into each marker tip, including at the start.
pub(super) fn marker_contacts(path: &BezPath) -> [Option<(Point, Vec2)>; 2] {
    let mut start = None;
    let mut end = None;
    for segment in path.segments() {
        let a = segment.start();
        let b = segment.end();
        let controls = match segment {
            PathSeg::Line(_) => [b, a],
            PathSeg::Quad(quad) => [quad.p1; 2],
            PathSeg::Cubic(cubic) => [cubic.p1, cubic.p2],
        };
        start = start.or_else(|| {
            [controls[0], controls[1], b]
                .into_iter()
                .find(|&p| p != a)
                .map(|p| (a, a - p))
        });
        if let Some(p) = [controls[1], controls[0], a].into_iter().find(|&p| p != b) {
            end = Some((b, b - p));
        }
    }
    [start, end]
}

/// Compatibility markers use a rotation-independent envelope around their SVG references.
fn legacy_marker_extent_radius(kind: BaseEdgeMarkerKind) -> Option<f64> {
    use BaseEdgeMarkerKind::*;

    const POINT_SCALE: f64 = 8.0 / 10.0;
    const CIRCLE_SCALE: f64 = 11.0 / 10.0;
    let radius = match kind {
        PointEnd => (5.0 * POINT_SCALE).hypot(5.0 * POINT_SCALE) + POINT_SCALE / 2.0,
        PointStart => (5.5 * POINT_SCALE).hypot(5.0 * POINT_SCALE) + POINT_SCALE / 2.0,
        CircleEnd | CircleStart => {
            (6.0 * CIRCLE_SCALE).hypot(0.0) + 5.0 * CIRCLE_SCALE + CIRCLE_SCALE / 2.0
        }
        CrossEnd | CrossStart => 11.0_f64.hypot(10.0 - 5.2) + 1.0,
        _ => return None,
    };
    Some(radius)
}
