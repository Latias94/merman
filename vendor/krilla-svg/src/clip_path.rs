use krilla::geom::{Path, PathBuilder};
use krilla::mask::{Mask, MaskType};
use krilla::paint::FillRule;
use krilla::surface::Surface;
use usvg::tiny_skia_path::Transform;

use crate::util::{convert_fill_rule, PathExt, UsvgTransformExt};
use crate::{group, ProcessContext};

pub(crate) fn render(
    clip_path: &usvg::ClipPath,
    surface: &mut Surface,
    process_context: &mut ProcessContext,
) -> u16 {
    let pop_count = clip_path
        .clip_path()
        .map_or(0, |inner| render(inner, surface, process_context));

    match as_single_path(clip_path) {
        Some((path, rule)) => surface.push_clip_path(&path, &rule),
        None => {
            let mask = render_mask(clip_path, surface, process_context);
            surface.push_mask(mask);
        }
    }

    pop_count + 1
}

enum Shape<'a> {
    Empty,
    Single(&'a usvg::Path, Transform),
    Complex,
}

impl Shape<'_> {
    fn union(self, other: Self) -> Self {
        match (self, other) {
            (Shape::Empty, shape) | (shape, Shape::Empty) => shape,
            _ => Shape::Complex,
        }
    }
}

fn as_single_path(clip_path: &usvg::ClipPath) -> Option<(Path, FillRule)> {
    match find_shape(clip_path.root(), clip_path.transform()) {
        Shape::Empty => Some((empty_path(), FillRule::NonZero)),
        Shape::Single(path, transform) => {
            let rule = convert_fill_rule(&path.fill()?.rule());
            let path = path
                .to_krilla()
                .transform(transform.to_krilla())
                .unwrap_or_else(empty_path);
            Some((path, rule))
        }
        Shape::Complex => None,
    }
}

fn find_shape(group: &usvg::Group, transform: Transform) -> Shape<'_> {
    let mut shape = Shape::Empty;

    for child in group.children() {
        let child_shape = match child {
            usvg::Node::Path(path) => {
                if path.is_visible() && path.fill().is_some() {
                    Shape::Single(path, transform)
                } else {
                    Shape::Empty
                }
            }
            usvg::Node::Group(group) => {
                if group.clip_path().is_some()
                    || group.mask().is_some()
                    || !group.filters().is_empty()
                {
                    Shape::Complex
                } else {
                    find_shape(group, transform.pre_concat(group.transform()))
                }
            }
            usvg::Node::Text(text) => {
                let flattened = text.flattened();
                find_shape(flattened, transform.pre_concat(flattened.transform()))
            }
            usvg::Node::Image(_) => Shape::Empty,
        };

        shape = shape.union(child_shape);
    }

    shape
}

fn empty_path() -> Path {
    let mut builder = PathBuilder::new();
    builder.move_to(0.0, 0.0);
    builder.line_to(0.0, 0.0);
    builder.finish().unwrap()
}

fn render_mask(
    clip_path: &usvg::ClipPath,
    surface: &mut Surface,
    process_context: &mut ProcessContext,
) -> Mask {
    let mut stream_builder = surface.stream_builder();
    let mut sub_surface = stream_builder.surface();

    sub_surface.push_transform(&clip_path.transform().to_krilla());
    group::render(clip_path.root(), &mut sub_surface, process_context);
    sub_surface.pop();

    sub_surface.finish();
    Mask::new(stream_builder.finish(), MaskType::Alpha)
}
