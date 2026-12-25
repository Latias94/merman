use krilla::geom::Rect;
use krilla::mask::Mask;
use krilla::paint::FillRule;
use krilla::surface::Surface;

use crate::util::{convert_mask_type, RectExt};
use crate::{group, ProcessContext};

/// Render a usvg `Mask` into a surface.
#[must_use]
pub(crate) fn render(
    mask: &usvg::Mask,
    surface: &mut Surface,
    process_context: &mut ProcessContext,
) -> u16 {
    let pop_count = mask
        .mask()
        .map_or(0, |inner| render(inner, surface, process_context));

    let clip_path = {
        let rect = mask.rect().to_rect();
        Rect::from_ltrb(rect.left(), rect.top(), rect.right(), rect.bottom())
            .unwrap()
            .to_clip_path()
    };

    let mut stream_builder = surface.stream_builder();
    let mut sub_surface = stream_builder.surface();
    sub_surface.push_clip_path(&clip_path, &FillRule::NonZero);
    group::render(mask.root(), &mut sub_surface, process_context);
    sub_surface.pop();
    sub_surface.finish();

    let mask = Mask::new(stream_builder.finish(), convert_mask_type(&mask.kind()));
    surface.push_mask(mask);
    pop_count + 1
}
