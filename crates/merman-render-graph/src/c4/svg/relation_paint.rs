use std::collections::HashMap;

use kurbo::{BezPath, ParamCurve, PathSeg, Point, Rect, RoundedRect, Shape, Vec2};
use merman_model::config::MermaidThemeId;
use merman_render_core::{
    Error, Result,
    resources::OperationWorkMeter,
    svg_output::cutout::path_intersects_rect,
    theme_svg::edge_label_background::{adaptive_text_ink, literal_fill},
};
use merman_theme_contract::v2::Color;

use super::super::{
    C4BoundaryLayout, C4RoutedRelation, SHAFT_CLEARANCE, theme::C4BoundaryBackground,
};
use super::RelationInk;

const BLACK: Color = Color::rgb(0, 0, 0);
const WHITE: Color = Color::rgb(255, 255, 255);
const EXTREME_INKS: [(&str, Color); 2] = [("#000000", BLACK), ("#FFFFFF", WHITE)];
const GRAPHIC_CONTRAST: f64 = 3.0;
const TEXT_CONTRAST: f64 = 4.5;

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
            if dark { Color::rgb(51, 51, 51) } else { WHITE }
        })
}

#[derive(Clone, Copy)]
struct Backdrop {
    colors: [Color; 2],
    authored: bool,
}

impl Backdrop {
    fn canvas(fill: Color) -> Self {
        Self {
            colors: [BLACK, WHITE].map(|host| fill.composite(host, 1.0)),
            authored: false,
        }
    }

    fn over(self, fill: Color, opacity: f64, authored: bool) -> Self {
        Self {
            colors: self.colors.map(|under| fill.composite(under, opacity)),
            authored: authored || (self.authored && (fill.channels()[3] < 255 || opacity < 1.0)),
        }
    }

    fn contrast(self, ink: Color) -> f64 {
        let [dark, light] = self.colors;
        // An unknown host can produce any luminance between these two composites.
        if dark != light
            && (dark.contrast(BLACK)..=light.contrast(BLACK)).contains(&ink.contrast(BLACK))
        {
            return 1.0;
        }
        ink.contrast(dark).min(ink.contrast(light))
    }

    fn pair_contrast(self, ink: Color, outline: Color) -> f64 {
        let [first, second] = [ink, outline].map(|color| color.contrast(BLACK));
        let [dark, light] = self.colors.map(|color| color.contrast(BLACK));
        let low = first.min(second);
        let high = first.max(second);
        // Contrast against black is proportional to luminance plus the WCAG offset.
        // The lighter ink wins below the geometric mean and the darker ink wins above it.
        let worst = (low * high).sqrt().clamp(dark, light);
        (high / worst).max(worst / low)
    }
}

struct Surface {
    frame: RoundedRect,
    backdrop: Backdrop,
}

/// Backgrounds in their SVG paint order. A fully covering surface hides earlier paint.
pub(super) struct BoundarySurfaces<'a> {
    canvas: Backdrop,
    ancestors: HashMap<&'a str, Backdrop>,
    surfaces: Vec<Surface>,
    work: &'a OperationWorkMeter,
}

impl<'a> BoundarySurfaces<'a> {
    pub(super) fn new(canvas: Option<Color>, work: &'a OperationWorkMeter) -> Self {
        Self {
            canvas: Backdrop::canvas(canvas.unwrap_or(Color::TRANSPARENT)),
            ancestors: HashMap::new(),
            surfaces: Vec::new(),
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
                    || Backdrop {
                        authored: parent.authored || background.authored,
                        ..Backdrop::canvas(Color::TRANSPARENT)
                    },
                    |fill| parent.over(fill, background.opacity, background.authored),
                );
                let rect = Rect::from_origin_size(
                    (boundary.x, boundary.y),
                    (boundary.width, boundary.height),
                );
                let radius = background.radius.parse().unwrap_or(0.0);
                self.surfaces.push(Surface {
                    frame: rect.to_rounded_rect(radius),
                    backdrop,
                });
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
        samples.clear();
        for surface in self.surfaces.iter().rev() {
            self.work.charge_emit_work(1)?;
            let overlap = bounds.intersect(surface.frame.rect());
            if overlap.area() <= 0.0 {
                continue;
            }
            let center = surface.frame.rect().center();
            if !surface.frame.contains(Point::new(
                center.x.clamp(overlap.x0, overlap.x1),
                center.y.clamp(overlap.y0, overlap.y1),
            )) {
                continue;
            }
            if [
                (bounds.x0, bounds.y0),
                (bounds.x0, bounds.y1),
                (bounds.x1, bounds.y0),
                (bounds.x1, bounds.y1),
            ]
            .into_iter()
            .all(|point| surface.frame.contains(point.into()))
            {
                samples.push(surface.backdrop);
                return Ok(());
            }
            if let Some((path, outset)) = shaft {
                self.work.charge_emit_work(path.elements().len())?;
                if !path_intersects_rect(path, surface.frame.rect(), outset) {
                    continue;
                }
            }
            samples.push(surface.backdrop);
        }
        samples.push(self.canvas);
        Ok(())
    }

    pub(super) fn shaft_and_markers<'ink>(
        &self,
        route: &C4RoutedRelation,
        ink: RelationInk<'ink>,
        outset: f64,
        has_marker: [bool; 2],
    ) -> Result<(RelationInk<'ink>, [RelationInk<'ink>; 2])> {
        self.work.charge_emit_work(route.path.len().div_ceil(16))?;
        let path = BezPath::from_svg(&route.path).map_err(|error| Error::InvalidModel {
            message: format!("c4: invalid canonical shaft: {error}"),
        })?;
        self.work.charge_emit_work(path.elements().len())?;
        let mut samples = Vec::new();
        self.samples(
            path.bounding_box().inflate(outset, outset),
            Some((&path, outset)),
            &mut samples,
        )?;
        let shaft = adapt_ink(ink, &samples, GRAPHIC_CONTRAST);

        let mut markers = [ink; 2];
        let mut segments = path.segments();
        let first = segments.next();
        for (index, segment) in [first, segments.last().or(first)].into_iter().enumerate() {
            if let Some(segment) = segment.filter(|_| has_marker[index]) {
                self.samples(marker_bounds(segment, index == 0), None, &mut samples)?;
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
            [
                Backdrop {
                    colors: [dark, light],
                    authored: true,
                },
            ] if dark == light => backing.map(|_| *dark),
            _ => backing,
        };
        Ok((ink, backing))
    }
}

fn marker_bounds(segment: PathSeg, start: bool) -> Rect {
    let curve = segment.to_cubic();
    let (anchor, controls) = if start {
        (segment.start(), [curve.p1, curve.p2, curve.p3])
    } else {
        (segment.end(), [curve.p2, curve.p1, curve.p0])
    };
    let Some(toward_shaft) = controls.into_iter().find(|&control| control != anchor) else {
        return Rect::from_points(anchor, anchor).inflate(11.0, 11.0);
    };
    let along = (toward_shaft - anchor).normalize();
    let wing = Vec2::new(along.y.abs(), along.x.abs()) * 5.5;
    // C4 arrows use a 10-by-10 marker and can add a half-unit rounded stroke.
    Rect::from_points(anchor - along, anchor + along * 10.0).inflate(wing.x, wing.y)
}

fn adapt_ink<'a>(ink: RelationInk<'a>, samples: &[Backdrop], minimum: f64) -> RelationInk<'a> {
    if !samples.iter().any(|sample| sample.authored) {
        return ink;
    }
    let Some(preferred) = literal_fill(ink.color).filter(|color| color.channels()[3] == 255) else {
        return ink;
    };
    let score = |color| {
        samples
            .iter()
            .map(|sample| sample.contrast(color))
            .fold(f64::INFINITY, f64::min)
    };
    if score(preferred) >= minimum {
        return RelationInk {
            outline: None,
            ..ink
        };
    }

    let worst = samples
        .iter()
        .flat_map(|sample| sample.colors)
        .min_by(|a, b| preferred.contrast(*a).total_cmp(&preferred.contrast(*b)));
    let adaptive = worst
        .and_then(|surface| adaptive_text_ink(surface, preferred))
        .and_then(|color| Color::parse(color).ok().map(|parsed| (color, parsed)));
    for (color, candidate) in adaptive.into_iter().chain(EXTREME_INKS) {
        if score(candidate) >= minimum {
            return RelationInk {
                color,
                outline: None,
            };
        }
    }

    for (_, outline) in EXTREME_INKS {
        if preferred.contrast(outline) >= minimum
            && samples
                .iter()
                .all(|sample| sample.pair_contrast(preferred, outline) >= minimum)
        {
            return RelationInk {
                outline: Some(outline),
                ..ink
            };
        }
    }
    // Black and white together cover the full range, including unknown embedding surfaces.
    let (color, outline) = if preferred.contrast(BLACK) >= preferred.contrast(WHITE) {
        ("#FFFFFF", BLACK)
    } else {
        ("#000000", WHITE)
    };
    RelationInk {
        color,
        outline: Some(outline),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classic_canvas_uses_configured_background_before_the_theme_default() {
        use serde_json::json;

        assert_eq!(classic_canvas(&json!({})), WHITE);
        assert_eq!(
            classic_canvas(&json!({"theme": "dark"})),
            Color::rgb(51, 51, 51)
        );
        assert_eq!(
            classic_canvas(&json!({"theme": "dark", "themeVariables": {"background": "#def"}})),
            Color::rgb(221, 238, 255)
        );
    }

    #[test]
    fn transparent_surfaces_keep_authored_ink_when_its_outline_covers_every_host() {
        let surface = Backdrop {
            authored: true,
            ..Backdrop::canvas(Color::TRANSPARENT)
        };
        let preferred = Color::rgb(170, 187, 204);
        assert_eq!(surface.contrast(preferred), 1.0);
        assert!(
            (surface.pair_contrast(preferred, BLACK) - preferred.contrast(BLACK).sqrt()).abs()
                < 1e-12
        );

        let ink = adapt_ink(
            RelationInk {
                color: "#AABBCC",
                outline: None,
            },
            &[surface],
            GRAPHIC_CONTRAST,
        );
        assert_eq!(ink.color, "#AABBCC");
        assert_eq!(ink.outline, Some(BLACK));

        for background in [BLACK, WHITE] {
            let solid = Backdrop::canvas(background);
            assert_eq!(
                solid.pair_contrast(preferred, BLACK),
                preferred
                    .contrast(background)
                    .max(BLACK.contrast(background))
            );
        }
    }
}
