use std::collections::BTreeSet;

use kurbo::{BezPath, ParamCurve, PathSeg, Point, Rect, Vec2};
use merman_model::families::block::BlockEdgeThickness;
use merman_render_core::{
    LayoutPoint, Result,
    svg_css::SvgId,
    svg_edge_parity::markers::{self, BaseEdgeMarkerKind},
    svg_output::SvgOutput,
    theme_svg::marker::CanonicalMarkerSpec,
};

use super::super::BlockEdgeMarkerTheme;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct BlockMarkerReference {
    kind: BaseEdgeMarkerKind,
    thick_point: bool,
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
        Self { kind, thick_point }
    }

    fn suffix(self) -> &'static str {
        if self.thick_point { "-thick" } else { "" }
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
                r#" marker-{position}="url(#{diagram_id}_block-{}{})""#,
                marker.kind.suffix(),
                marker.suffix(),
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
    ink: &str,
    native: bool,
) -> Result<()> {
    if used.is_empty() {
        return Ok(());
    }
    out.push_str("<defs>");
    for marker in used {
        let suffix = marker.kind.suffix();
        if let Some(spec) = marker.spec(theme) {
            spec.write_definition(
                out,
                format_args!("{diagram_id}_block-{suffix}{}", marker.suffix()),
                ink,
            )?;
        } else {
            let mut fragment = String::new();
            let style = if native && marker.kind.cross() {
                "fill:none;"
            } else {
                ""
            };
            markers::push_base_edge_marker(
                &mut fragment,
                diagram_id,
                "block",
                marker.kind,
                suffix,
                style,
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
