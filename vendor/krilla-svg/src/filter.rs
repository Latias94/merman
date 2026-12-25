use krilla::geom::Size;
use krilla::image::Image;
use krilla::surface::Surface;
use usvg::tiny_skia_path::Transform;

use crate::util::KrillaTransformExt;
use crate::ProcessContext;

/// Render a filter into a surface by rasterizing it with `resvg` and drawing
/// the image.
///
/// Returns `None` if converting the filter was unsuccessful.
pub(crate) fn render(
    group: &usvg::Group,
    surface: &mut Surface,
    process_context: &ProcessContext,
) -> Option<()> {
    let group_layer_bbox = group.layer_bounding_box()?;
    let abs_layer_bbox = group.abs_layer_bounding_box()?;
    let layer_bbox = group_layer_bbox.transform(group.transform())?;

    let filter_settings = process_context.svg_settings.filter;

    let raster_scale = {
        // Find out what dimensions the SVG will actually have in user space units inside of the
        // PDF by composing the parent CTM and group transform before transforming the bbox.
        let actual_transform = surface.ctm().to_usvg().pre_concat(group.transform());
        let actual_bbox = group_layer_bbox.transform(actual_transform)?;
        let scale = (actual_bbox.width() / layer_bbox.width())
            .max(actual_bbox.height() / layer_bbox.height())
            * filter_settings.dpi
            / 72.0;

        match filter_settings.max_size {
            Some(max_size) => {
                let max_size = max_size as f32;
                let max_scale = (max_size / layer_bbox.width()).min(max_size / layer_bbox.height());
                scale.min(max_scale)
            }
            None => scale,
        }
    };

    let pixmap_size = Size::from_wh(
        layer_bbox.width() * raster_scale,
        layer_bbox.height() * raster_scale,
    )?;
    let width = pixmap_size.width().round() as u32;
    let height = pixmap_size.height().round() as u32;

    let mut pixmap = tiny_skia::Pixmap::new(width, height)?;

    let initial_transform = Transform::from_scale(raster_scale, raster_scale)
        .pre_concat(Transform::from_translate(-layer_bbox.x(), -layer_bbox.y()))
        // This one is a hack because resvg::render_node will take the absolute layer bbox into consideration
        // and translate by -layer_bbox.x() and -layer_bbox.y(), but we don't want that, so we
        // inverse it.
        .pre_concat(Transform::from_translate(
            abs_layer_bbox.x(),
            abs_layer_bbox.y(),
        ));

    resvg::render_node(
        &usvg::Node::Group(Box::new(group.clone())),
        initial_transform,
        &mut pixmap.as_mut(),
    )?;

    let image = Image::from_rgba8(pixmap.take_demultiplied(), width, height);
    let size = Size::from_wh(layer_bbox.width(), layer_bbox.height())?;

    surface.push_transform(&krilla::geom::Transform::from_translate(
        layer_bbox.x(),
        layer_bbox.y(),
    ));
    surface.draw_image(image, size);
    surface.pop();

    Some(())
}
