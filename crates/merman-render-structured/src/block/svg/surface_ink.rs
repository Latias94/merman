use kurbo::{Rect, RoundedRect};
use merman_model::families::block::BlockClassDef;
use merman_render_core::{
    Result,
    config::DiagramLook,
    resources::OperationWorkMeter,
    theme_svg::{
        contrast::{Backdrop, GRAPHIC_CONTRAST, InkResolver, SurfaceStack},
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

#[derive(Clone, Copy)]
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

    #[cfg(feature = "layout-shoal")]
    pub(super) fn caption_backdrop(
        layers: &[Self],
        center: kurbo::Point,
        canvas: Color,
        work: &OperationWorkMeter,
    ) -> Result<Option<Color>> {
        use kurbo::Shape as _;

        work.charge_emit_work(layers.len())?;
        let mut backdrop = Some(canvas);
        for layer in layers.iter().filter(|layer| layer.contour.contains(center)) {
            backdrop = match layer.paint {
                Some(paint) if paint.opacity == 1.0 && paint.fill.channels()[3] == u8::MAX => {
                    Some(paint.fill)
                }
                Some(paint) => backdrop.map(|under| paint.fill.composite(under, paint.opacity)),
                None => None,
            };
        }
        Ok(backdrop)
    }
}

pub(super) struct CompositeSurfaces<'a> {
    stack: SurfaceStack<'a>,
    ink: InkResolver,
}

impl<'a> CompositeSurfaces<'a> {
    pub(super) fn prepare(
        layers: &[CompositeSurface],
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
        let mut samples = Vec::new();
        for layer in layers {
            if let Some(paint) = layer.paint {
                stack.push_fill_or_unknown(
                    layer.contour,
                    paint.fill,
                    paint.opacity,
                    paint.authored,
                    &mut samples,
                )?;
            } else {
                // Preserve contrast adaptation for other composites; treat unresolved CSS locally.
                stack.push_unknown(layer.contour, true)?;
            }
        }
        Ok(Some(Self {
            stack,
            ink: InkResolver::default(),
        }))
    }

    pub(super) fn near_authored_surface(&self, bounds: Rect) -> bool {
        self.stack.has_authored_surface(bounds)
    }

    pub(super) fn ink<'ink>(
        &mut self,
        default_ink: &'ink str,
        bounds: Rect,
        mut touches: impl FnMut(Rect) -> Result<bool>,
    ) -> Result<Option<(&'ink str, Option<Color>)>> {
        self.ink.paint(
            &self.stack,
            bounds,
            default_ink,
            GRAPHIC_CONTRAST,
            &mut touches,
        )
    }
}
