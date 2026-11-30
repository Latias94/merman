use std::collections::HashMap;

use kurbo::{BezPath, ParamCurve, PathSeg, Rect, Shape, Vec2};
use merman_model::config::MermaidThemeId;
use merman_render_core::{
    Result,
    resources::OperationWorkMeter,
    svg_output::cutout::path_intersects_rect,
    theme_svg::{
        contrast::{self, Backdrop, GRAPHIC_CONTRAST, SurfaceStack, TEXT_CONTRAST},
        edge_label_background::literal_fill,
        marker::MarkerCasing,
    },
};
use merman_theme_contract::v2::Color;

use super::super::{
    C4BoundaryLayout, C4RoutedRelation, SHAFT_CLEARANCE, theme::C4BoundaryBackground,
};
use super::RelationInk;

pub(super) fn classic_canvas(config: &serde_json::Value) -> Color {
    config
        .pointer("/themeVariables/background")
        .and_then(serde_json::Value::as_str)
        .and_then(literal_fill)
        .unwrap_or_else(|| {
            let dark = config
                .get("theme")
                .and_then(serde_json::Value::as_str)
                .and_then(|theme| MermaidThemeId::parse(theme).ok())
                .is_some_and(MermaidThemeId::is_dark);
            if dark {
                Color::rgb(51, 51, 51)
            } else {
                Color::rgb(255, 255, 255)
            }
        })
}

/// Backgrounds in their SVG paint order. A fully covering surface hides earlier paint.
pub(super) struct BoundarySurfaces<'a> {
    canvas: Backdrop,
    ancestors: HashMap<&'a str, Backdrop>,
    surfaces: SurfaceStack<'a>,
    work: &'a OperationWorkMeter,
}

impl<'a> BoundarySurfaces<'a> {
    pub(super) fn new(canvas: Option<Color>, work: &'a OperationWorkMeter) -> Self {
        let canvas = Backdrop::new(canvas.unwrap_or(Color::TRANSPARENT), false);
        Self {
            canvas,
            ancestors: HashMap::new(),
            surfaces: SurfaceStack::new(canvas, work),
            work,
        }
    }

    pub(super) fn push(
        &mut self,
        boundary: &'a C4BoundaryLayout,
        background: Option<&C4BoundaryBackground<'_>>,
    ) -> Result<()> {
        self.work.charge_emit_work(1)?;
        let parent = self
            .ancestors
            .get(boundary.parent_boundary.as_str())
            .copied()
            .unwrap_or(self.canvas);
        let mut backdrop = parent;
        if let Some(background) = background {
            let fill = literal_fill(background.fill);
            if !fill.is_some_and(|fill| fill.channels()[3] == 0) {
                backdrop = fill.map_or_else(
                    || {
                        Backdrop::new(
                            Color::TRANSPARENT,
                            parent.is_authored() || background.authored,
                        )
                    },
                    |fill| parent.over(fill, background.opacity, background.authored),
                );
                let rect = Rect::from_origin_size(
                    (boundary.x, boundary.y),
                    (boundary.width, boundary.height),
                );
                let radius = background.radius.parse().unwrap_or(0.0);
                self.surfaces.push(rect.to_rounded_rect(radius), backdrop)?;
            }
        }
        self.ancestors.insert(&boundary.alias, backdrop);
        Ok(())
    }

    fn samples(
        &self,
        bounds: Rect,
        shaft: Option<(&BezPath, f64)>,
        samples: &mut Vec<Backdrop>,
    ) -> Result<()> {
        self.surfaces.sample(bounds, samples, |rect| {
            if let Some((path, outset)) = shaft {
                self.work.charge_emit_work(path.elements().len())?;
                Ok(path_intersects_rect(path, rect, outset))
            } else {
                Ok(true)
            }
        })
    }

    pub(super) fn shaft_and_markers<'ink>(
        &self,
        path: &BezPath,
        ink: RelationInk<'ink>,
        outset: f64,
        has_marker: [bool; 2],
        casing: Option<MarkerCasing>,
    ) -> Result<(RelationInk<'ink>, [RelationInk<'ink>; 2])> {
        self.work.charge_emit_work(path.elements().len())?;
        let mut samples = Vec::new();
        self.samples(
            path.bounding_box().inflate(outset, outset),
            Some((path, outset)),
            &mut samples,
        )?;
        let shaft = adapt_ink(ink, &samples, GRAPHIC_CONTRAST);

        let mut markers = [ink; 2];
        let mut segments = path.segments();
        let first = segments.next();
        for (index, segment) in [first, segments.last().or(first)].into_iter().enumerate() {
            if let Some(segment) = segment.filter(|_| has_marker[index]) {
                self.samples(
                    marker_bounds(segment, index == 0, casing),
                    None,
                    &mut samples,
                )?;
                markers[index] = adapt_ink(ink, &samples, GRAPHIC_CONTRAST);
            }
        }
        Ok((shaft, markers))
    }

    pub(super) fn caption<'ink>(
        &self,
        route: &C4RoutedRelation,
        ink: RelationInk<'ink>,
        backing: Option<Color>,
    ) -> Result<(RelationInk<'ink>, Option<Color>)> {
        let Some(bounds) = route.shaft_cutout else {
            return Ok((ink, backing));
        };
        let mut samples = Vec::new();
        self.samples(
            bounds.inflate(-SHAFT_CLEARANCE, -SHAFT_CLEARANCE),
            None,
            &mut samples,
        )?;
        let ink = adapt_ink(ink, &samples, TEXT_CONTRAST);
        let backing = match samples.as_slice() {
            [surface] if surface.is_authored() => {
                backing.map(|original| surface.opaque_color().unwrap_or(original))
            }
            _ => backing,
        };
        Ok((ink, backing))
    }
}

fn marker_bounds(segment: PathSeg, start: bool, casing: Option<MarkerCasing>) -> Rect {
    let curve = segment.to_cubic();
    let (anchor, controls) = if start {
        (segment.start(), [curve.p1, curve.p2, curve.p3])
    } else {
        (segment.end(), [curve.p2, curve.p1, curve.p0])
    };
    let Some(toward_shaft) = controls.into_iter().find(|&control| control != anchor) else {
        return Rect::from_points(anchor, anchor).inflate(11.0, 11.0);
    };
    let outward = anchor - toward_shaft;
    if let Some(bounds) =
        casing.and_then(|casing| casing.bounds([anchor.x, anchor.y], [outward.x, outward.y]))
    {
        return Rect::new(bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y);
    }
    let along = (toward_shaft - anchor).normalize();
    let wing = Vec2::new(along.y.abs(), along.x.abs()) * 5.5;
    // C4 arrows use a 10-by-10 marker and can add a half-unit rounded stroke.
    Rect::from_points(anchor - along, anchor + along * 10.0).inflate(wing.x, wing.y)
}

fn adapt_ink<'a>(ink: RelationInk<'a>, samples: &[Backdrop], minimum: f64) -> RelationInk<'a> {
    contrast::resolve(ink.color, samples, minimum)
        .map_or(ink, |(color, outline)| RelationInk { color, outline })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_canvas_uses_configured_background_before_the_theme_default() {
        use serde_json::json;

        assert_eq!(classic_canvas(&json!({})), Color::rgb(255, 255, 255));
        assert_eq!(
            classic_canvas(&json!({"theme": "dark"})),
            Color::rgb(51, 51, 51)
        );
        assert_eq!(
            classic_canvas(&json!({"theme": "dark", "themeVariables": {"background": "#def"}})),
            Color::rgb(221, 238, 255)
        );
    }
}
