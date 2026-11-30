use kurbo::{BezPath, Rect, RoundedRect};
use merman_model::families::block::BlockClassDef;
use merman_render_core::{
    Result,
    config::DiagramLook,
    resources::OperationWorkMeter,
    svg_output::cutout::path_intersects_rect,
    theme_svg::{
        contrast::{self, Backdrop, GRAPHIC_CONTRAST, SurfaceStack},
        edge_label_background::{literal_fill, literal_opacity},
    },
};
use merman_theme_contract::v2::Color;

use super::super::{
    BlockCssThemeBinding, BlockNodeSource, BlockRectangleKind, BlockShapeBoundary,
    BlockShapeGeometry, node_binding::BlockNodeTerminalBinding,
};

pub(super) struct CompositeSurface {
    contour: RoundedRect,
    paint: Option<CompositePaint>,
}

struct CompositePaint {
    fill: Color,
    opacity: f64,
    authored: bool,
}

impl CompositeSurface {
    pub(super) fn prepare(
        geometry: &BlockShapeGeometry,
        node: &BlockNodeSource<'_>,
        binding: &BlockNodeTerminalBinding,
        definitions: &indexmap::IndexMap<String, BlockClassDef>,
        theme: &BlockCssThemeBinding,
        work: &OperationWorkMeter,
    ) -> Result<Option<Self>> {
        let BlockShapeBoundary::Rectangle {
            width,
            height,
            radius,
            kind: BlockRectangleKind::Composite,
        } = geometry.boundary
        else {
            return Ok(None);
        };
        work.charge_emit_work(1)?;
        let rect = Rect::from_center_size(
            (geometry.allocated.x, geometry.allocated.y),
            (width, height),
        );
        if !rect.is_finite() || rect.area() <= 0.0 {
            return Ok(None);
        }
        let paint = binding
            .surface_styles(node.classes, definitions, work, false)?
            .and_then(|[fill, opacity, fill_opacity]| {
                let palette_fill = node.color_index.and_then(|index| {
                    let palette = &theme.palette;
                    if palette.is_empty()
                        || DiagramLook::from_raw(Some(&theme.look)).as_str() != theme.palette_look
                    {
                        return None;
                    }
                    palette[index % palette.len()].1.as_deref()
                });
                let effective_fill = fill.or(palette_fill).unwrap_or(&theme.cluster_bkg);
                let opacity = opacity.map_or(Some(1.0), literal_opacity)?
                    * fill_opacity.map_or(Some(1.0), literal_opacity)?;
                Some(CompositePaint {
                    fill: literal_fill(effective_fill)?,
                    opacity,
                    authored: fill.is_some() || opacity < 1.0,
                })
            });
        Ok(Some(Self {
            contour: rect.to_rounded_rect(radius),
            paint,
        }))
    }
}

pub(super) struct CompositeSurfaces<'a> {
    stack: SurfaceStack<'a>,
    authored_bounds: Rect,
    samples: Vec<Backdrop>,
    work: &'a OperationWorkMeter,
}

impl<'a> CompositeSurfaces<'a> {
    pub(super) fn prepare(
        layers: Vec<CompositeSurface>,
        canvas: Color,
        work: &'a OperationWorkMeter,
    ) -> Result<Option<Self>> {
        work.charge_emit_work(layers.len())?;
        if !layers.iter().any(|layer| {
            layer.paint.as_ref().is_some_and(|paint| {
                paint.authored && paint.opacity > 0.0 && paint.fill.channels()[3] > 0
            })
        }) {
            return Ok(None);
        }

        let mut stack = SurfaceStack::new(Backdrop::new(canvas, false), work);
        let mut authored_bounds: Option<Rect> = None;
        let mut samples = Vec::new();
        for layer in layers {
            let Some(paint) = layer.paint else {
                // Unresolved CSS can change the fill or its contour. Leave the edge paint to CSS.
                return Ok(None);
            };
            let alpha = paint.fill.channels()[3];
            if paint.opacity == 0.0 || alpha == 0 {
                continue;
            }
            let backdrop = if paint.opacity == 1.0 && alpha == u8::MAX {
                Backdrop::new(paint.fill, paint.authored)
            } else {
                // A nested translucent shell can be composited over its containing shell. A
                // partly overlapping underlay would vary across this rectangle.
                stack.sample(layer.contour.rect(), &mut samples, |_| Ok(true))?;
                let [under] = samples.as_slice() else {
                    return Ok(None);
                };
                under.over(paint.fill, paint.opacity, paint.authored)
            };
            if backdrop.is_authored() {
                let rect = layer.contour.rect();
                authored_bounds = Some(authored_bounds.map_or(rect, |bounds| bounds.union(rect)));
            }
            stack.push(layer.contour, backdrop)?;
        }
        Ok(authored_bounds.map(|authored_bounds| Self {
            stack,
            authored_bounds,
            samples,
            work,
        }))
    }

    pub(super) fn near_authored_surface(&self, bounds: Rect) -> bool {
        self.authored_bounds.intersect(bounds).area() > 0.0
    }

    pub(super) fn ink<'ink>(
        &mut self,
        default_ink: &'ink str,
        bounds: Rect,
        shaft: Option<(&BezPath, f64)>,
    ) -> Result<Option<(&'ink str, Option<Color>)>> {
        self.work.charge_emit_work(1)?;
        if !self.near_authored_surface(bounds) {
            return Ok(None);
        }
        self.stack.sample(bounds, &mut self.samples, |rect| {
            if let Some((path, outset)) = shaft {
                self.work.charge_emit_work(path.elements().len())?;
                Ok(path_intersects_rect(path, rect, outset))
            } else {
                Ok(true)
            }
        })?;
        self.work.charge_emit_work(
            self.samples
                .len()
                .saturating_add(default_ink.len().div_ceil(32)),
        )?;
        Ok(
            contrast::resolve(default_ink, &self.samples, GRAPHIC_CONTRAST)
                .filter(|&(ink, outline)| ink != default_ink || outline.is_some()),
        )
    }
}
