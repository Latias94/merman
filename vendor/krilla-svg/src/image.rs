use krilla::geom::{Rect, Size};
use krilla::image::Image;
use krilla::paint::FillRule;
use krilla::surface::Surface;
use usvg::ImageKind;

use crate::util::RectExt;
use crate::ProcessContext;

/// Render an image into a surface.
///
/// Returns `None` if the image could not be rendered.
pub(crate) fn render(
    image: &usvg::Image,
    surface: &mut Surface,
    process_context: &mut ProcessContext,
) -> Option<()> {
    if !image.is_visible() {
        return Some(());
    }

    let size = Size::from_wh(image.size().width(), image.size().height()).unwrap();

    let image = match image.kind() {
        ImageKind::JPEG(d) => Image::from_jpeg(d.clone().into(), false),
        ImageKind::PNG(d) => Image::from_png(d.clone().into(), false),
        ImageKind::GIF(d) => Image::from_gif(d.clone().into(), false),
        ImageKind::WEBP(d) => Image::from_webp(d.clone().into(), false),
        ImageKind::SVG(t) => {
            let clip_path =
                Rect::from_xywh(0.0, 0.0, t.size().width(), t.size().height())?.to_clip_path();
            surface.push_clip_path(&clip_path, &FillRule::NonZero);
            crate::render_tree(t, process_context.svg_settings, surface);
            surface.pop();
            return Some(());
        }
    };

    surface.draw_image(image.ok()?, size);

    Some(())
}
