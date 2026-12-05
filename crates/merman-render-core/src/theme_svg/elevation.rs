#[cfg(feature = "theme-elevation")]
use std::{
    collections::HashMap,
    fmt::{self, Write},
};

use kurbo::Rect;
#[cfg(feature = "theme-elevation")]
use kurbo::{BezPath, PathEl, Point, Shape};
use merman_theme_contract::v2::{Elevation, ShadowLayer};

#[cfg(feature = "theme-elevation")]
use super::canvas::write_color;
use crate::number_format::OUTLINE_OUTSET;
#[cfg(feature = "theme-elevation")]
use crate::number_format::{canonical_number as number, stabilize_outline_coordinate};
#[cfg(feature = "lean-paint-scene")]
use crate::paint_scene::{SceneBox, SceneColor, ScenePaint, SceneRect};

fn visible_layers(elevation: &Elevation) -> impl Iterator<Item = ShadowLayer> + '_ {
    let (stack, glow) = match elevation {
        Elevation::Flat => (&[][..], None),
        Elevation::Shadows { layers } => (layers.as_ref(), None),
        Elevation::Glow {
            color,
            blur,
            opacity,
        } => (
            &[][..],
            Some(ShadowLayer::new(0.0, 0.0, *blur, *color, *opacity)),
        ),
    };
    stack.iter().copied().chain(glow).filter(visible)
}

fn visible(layer: &ShadowLayer) -> bool {
    layer.opacity > 0.0 && layer.color.channels()[3] != 0
}

fn blur_region(bounds: Rect, blur: f64) -> Rect {
    let spread = 4.0 * blur.max(0.0);
    bounds.inflate(spread, spread)
}

#[cfg(feature = "theme-elevation")]
struct ShadowPoint(Point);

#[cfg(feature = "theme-elevation")]
impl fmt::Display for ShadowPoint {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            out,
            "{},{}",
            stabilize_outline_coordinate(self.0.x),
            stabilize_outline_coordinate(self.0.y),
        )
    }
}

#[cfg(feature = "theme-elevation")]
fn write_shadow_path(out: &mut impl Write, silhouette: &BezPath) -> fmt::Result {
    for element in silhouette.elements() {
        match *element {
            PathEl::MoveTo(a) => write!(out, "M{}", ShadowPoint(a))?,
            PathEl::LineTo(a) => write!(out, "L{}", ShadowPoint(a))?,
            PathEl::QuadTo(a, b) => write!(out, "Q{} {}", ShadowPoint(a), ShadowPoint(b))?,
            PathEl::CurveTo(a, b, c) => {
                write!(
                    out,
                    "C{} {} {}",
                    ShadowPoint(a),
                    ShadowPoint(b),
                    ShadowPoint(c)
                )?;
            }
            PathEl::ClosePath => out.write_char('Z')?,
        }
    }
    Ok(())
}

/// Bounds of the depth layer in the surface's position-independent coordinates.
pub fn bounds(elevation: &Elevation, surface: Rect) -> Rect {
    layer_bounds(elevation, surface, OUTLINE_OUTSET)
}

fn layer_bounds(elevation: &Elevation, surface: Rect, outline_outset: f64) -> Rect {
    let outline = surface.inflate(outline_outset, outline_outset);
    visible_layers(elevation).fold(surface, |bounds, layer| {
        bounds.union(blur_region(outline, layer.blur) + kurbo::Vec2::new(layer.dx, layer.dy))
    })
}

/// A filter-free shadow stack that can be painted with compact scene contours.
#[cfg(feature = "lean-paint-scene")]
#[derive(Clone, Copy)]
pub struct HardShadows<'a>(&'a Elevation);

#[cfg(feature = "lean-paint-scene")]
impl<'a> HardShadows<'a> {
    pub fn resolve(elevation: &'a Elevation) -> Option<Self> {
        match elevation {
            Elevation::Flat => Some(Self(elevation)),
            Elevation::Shadows { layers } if layers.iter().all(|layer| layer.blur == 0.0) => {
                Some(Self(elevation))
            }
            _ => None,
        }
    }

    pub fn layer_count(self) -> usize {
        visible_layers(self.0).count()
    }

    pub fn bounds(self, surface: SceneBox) -> Rect {
        layer_bounds(
            self.0,
            Rect::from_origin_size((surface.x, surface.y), (surface.width, surface.height)),
            0.0,
        )
    }

    pub fn layers(self) -> impl Iterator<Item = (kurbo::Vec2, ScenePaint)> + 'a {
        visible_layers(self.0).map(|layer| {
            let [red, green, blue, alpha] = layer.color.channels().map(f64::from);
            (
                kurbo::Vec2::new(layer.dx, layer.dy),
                ScenePaint {
                    fill: Some(SceneColor {
                        red,
                        green,
                        blue,
                        alpha: alpha / 255.0 * layer.opacity,
                    }),
                    stroke: None,
                },
            )
        })
    }

    pub fn rectangles(
        self,
        surface: SceneBox,
        radius: f64,
    ) -> impl Iterator<Item = SceneRect> + 'a {
        self.layers().map(move |(offset, paint)| SceneRect {
            bounds: SceneBox {
                x: surface.x + offset.x,
                y: surface.y + offset.y,
                ..surface
            },
            radius,
            paint,
        })
    }
}

/// Shares identical local blur regions across silhouettes in one SVG document.
#[cfg(feature = "theme-elevation")]
#[derive(Default)]
pub struct DepthFilters(HashMap<[u64; 5], String>);

#[cfg(feature = "theme-elevation")]
impl DepthFilters {
    /// Emits a label-free copy of a silhouette below the graph's connectors and foreground,
    /// reusing an existing `<filter>` definition whenever the local blur region matches.
    pub fn write_depth(
        &mut self,
        out: &mut impl Write,
        elevation: &Elevation,
        id: &str,
        silhouette: &BezPath,
        center: (f64, f64),
    ) -> fmt::Result {
        let mut layers = visible_layers(elevation).enumerate().peekable();
        if layers.peek().is_none() {
            return Ok(());
        }

        let mut filter_bounds = None;
        let id = crate::xml::escape_attr(id);
        for (index, layer) in layers {
            write!(
                out,
                r#"<g data-merman-theme-depth="node" aria-hidden="true" pointer-events="none" transform="translate({},{})">"#,
                number(center.0 + layer.dx),
                number(center.1 + layer.dy)
            )?;
            let filter = if layer.blur > 0.0 {
                use std::collections::hash_map::Entry;

                let bounds = *filter_bounds.get_or_insert_with(|| {
                    silhouette
                        .bounding_box()
                        .inflate(OUTLINE_OUTSET, OUTLINE_OUTSET)
                });
                let region = blur_region(bounds, layer.blur);
                let key = [
                    region.x0,
                    region.y0,
                    region.width(),
                    region.height(),
                    layer.blur,
                ]
                .map(f64::to_bits);
                Some(match self.0.entry(key) {
                    Entry::Occupied(entry) => entry.into_mut().as_str(),
                    Entry::Vacant(entry) => {
                        let name = format!("{id}-merman-depth-{index}");
                        write_blur_filter(out, &name, region, layer.blur)?;
                        entry.insert(name).as_str()
                    }
                })
            } else {
                None
            };
            out.write_str(r#"<path d=""#)?;
            write_shadow_path(out, silhouette)?;
            out.write_str(r#"" stroke="none" "#)?;
            write_color(out, "fill", layer.color, layer.opacity)?;
            if let Some(filter) = filter {
                write!(out, r#" filter="url(#{filter})""#)?;
            }
            out.write_str("/></g>")?;
        }
        Ok(())
    }
}

#[cfg(feature = "theme-elevation")]
fn write_blur_filter(out: &mut impl Write, id: &str, region: Rect, blur: f64) -> fmt::Result {
    write!(
        out,
        r#"<defs><filter id="{id}" filterUnits="userSpaceOnUse" x="{}" y="{}" width="{}" height="{}" color-interpolation-filters="sRGB"><feGaussianBlur stdDeviation="{}"/></filter></defs>"#,
        number(region.x0),
        number(region.y0),
        number(region.width()),
        number(region.height()),
        number(blur)
    )
}

#[cfg(all(test, feature = "theme-elevation"))]
mod tests {
    use super::*;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
    use crate::svg_output::BoundedSvgOutput;
    use merman_theme_contract::v2::Color;

    #[test]
    fn equivalent_shadow_contours_share_svg_precision_and_stay_inside_their_bounds() {
        let mut silhouette = BezPath::new();
        silhouette.move_to((0.0, 0.0));
        silhouette.line_to((0.0, 10.125_000_006));
        silhouette.quad_to((5.123_456_789, 12.0), (11.0, 10.0));
        silhouette.curve_to((12.0, 8.0), (13.0, 2.0), (10.0, 0.0));
        silhouette.close_path();

        let mut path = String::new();
        write_shadow_path(&mut path, &silhouette).unwrap();
        assert_eq!(
            path,
            "M0,0L0,10.12500001Q5.12345679,12 11,10C12,8 13,2 10,0Z"
        );
        let shadow = BezPath::from_svg(&path).unwrap().bounding_box();
        let original = silhouette.bounding_box();
        assert_eq!(
            original
                .inflate(OUTLINE_OUTSET, OUTLINE_OUTSET)
                .union(shadow),
            original.inflate(OUTLINE_OUTSET, OUTLINE_OUTSET)
        );

        let mut adjacent = String::new();
        let mut close = silhouette.clone();
        close.apply_affine(kurbo::Affine::translate((0.0, f64::EPSILON)));
        write_shadow_path(&mut adjacent, &close).unwrap();
        assert_eq!(path, adjacent);
    }

    #[test]
    fn shadow_path_writes_obey_the_document_svg_budget() {
        let mut silhouette = BezPath::new();
        silhouette.move_to((0.0, 0.0));
        for index in 1..20 {
            silhouette.line_to((f64::from(index) + 0.123_456_78, 3.0));
        }
        silhouette.close_path();
        let elevation = Elevation::Shadows {
            layers: [ShadowLayer::new(2.0, 3.0, 0.0, Color::rgb(0, 0, 0), 1.0)].into(),
        };
        let mut expected = String::new();
        let mut expected_filters = DepthFilters::default();
        expected_filters
            .write_depth(&mut expected, &elevation, "shadow", &silhouette, (0.0, 0.0))
            .unwrap();
        for limit in [expected.len(), expected.len() / 2] {
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, limit)
                .unwrap();
            let meter = OperationWorkMeter::new(policy);
            let mut out = BoundedSvgOutput::new(&meter);
            let mut filters = DepthFilters::default();
            let result =
                filters.write_depth(&mut out, &elevation, "shadow", &silhouette, (0.0, 0.0));
            if limit == expected.len() {
                assert_eq!(out.finish().unwrap(), expected);
            } else {
                assert!(result.is_err());
                assert!(out.finish().is_err());
            }
        }
    }

    #[test]
    fn equal_local_silhouettes_share_one_blur_filter_definition() {
        let silhouette = Rect::new(0.0, 0.0, 120.0, 48.0).to_path(0.1);
        let elevation = Elevation::Shadows {
            layers: [ShadowLayer::new(0.0, 4.0, 6.0, Color::rgb(0, 0, 0), 0.2)].into(),
        };
        let mut out = String::new();
        let mut filters = DepthFilters::default();
        filters
            .write_depth(&mut out, &elevation, "node-0", &silhouette, (10.0, 20.0))
            .unwrap();
        filters
            .write_depth(&mut out, &elevation, "node-1", &silhouette, (200.0, 20.0))
            .unwrap();
        assert_eq!(out.matches("<filter ").count(), 1, "{out}");
        assert_eq!(
            out.matches(r#"filter="url(#node-0-merman-depth-0)""#)
                .count(),
            2,
            "{out}"
        );
    }

    #[test]
    fn negative_blur_never_shrinks_translated_shadow_bounds() {
        let elevation = Elevation::Shadows {
            layers: [ShadowLayer::new(10.0, 10.0, -3.0, Color::rgb(0, 0, 0), 0.5)].into(),
        };
        let rect = Rect::new(0.0, 0.0, 20.0, 20.0);
        let computed = bounds(&elevation, rect);
        assert!(computed.x1 >= 30.0 && computed.y1 >= 30.0, "{computed:?}");
    }
}
