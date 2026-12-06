// Copyright 2022 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::mem;
use std::sync::Arc;

use tiny_skia_path::{NonZeroRect, Transform};

use crate::text::cache::FontCache;
use crate::*;

fn set_group_visibility(group: &mut Group, visible: bool) {
    for child in &mut group.children {
        set_node_visibility(child, visible);
    }
}

fn set_node_visibility(node: &mut Node, visible: bool) {
    match node {
        Node::Group(group) => set_group_visibility(group, visible),
        Node::Path(path) => path.visible = visible,
        Node::Image(image) => image.visible = visible,
        Node::Text(text) => set_group_visibility(&mut text.flattened, visible),
    }
}

fn resolve_rendering_mode(mode: TextRendering) -> ShapeRendering {
    match mode {
        TextRendering::OptimizeSpeed => ShapeRendering::CrispEdges,
        TextRendering::OptimizeLegibility => ShapeRendering::GeometricPrecision,
        TextRendering::GeometricPrecision => ShapeRendering::GeometricPrecision,
    }
}

fn push_outline_paths(
    span: &layout::Span,
    builder: &mut tiny_skia_path::PathBuilder,
    new_children: &mut Vec<Node>,
    rendering_mode: ShapeRendering,
    abs_transform: Transform,
) {
    let builder = mem::replace(builder, tiny_skia_path::PathBuilder::new());

    if let Some(data) = builder.finish() {
        let path = Path::new(
            Box::default(),
            span.visible,
            span.fill.clone(),
            span.stroke.clone(),
            span.paint_order,
            rendering_mode,
            Arc::new(data),
            abs_transform,
        );
        new_children.push(Node::Path(Box::new(path)));
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn flatten(
    id: String,
    mode: TextRendering,
    abs_transform: Transform,
    spans: &[layout::Span],
    resource_options: &crate::Options,
    budget: &std::rc::Rc<crate::parser::ParseBudget>,
    limit_exceeded: &mut bool,
    fonts: &mut FontCache,
) -> Option<(Group, NonZeroRect)> {
    let mut new_children = vec![];

    let rendering_mode = resolve_rendering_mode(mode);

    for span in spans {
        if let Some(path) = span.overline.as_ref() {
            let mut path = path.clone();
            path.rendering_mode = rendering_mode;
            new_children.push(Node::Path(path));
        }

        if let Some(path) = span.underline.as_ref() {
            let mut path = path.clone();
            path.rendering_mode = rendering_mode;
            new_children.push(Node::Path(path));
        }

        // Instead of always processing each glyph separately, we always collect
        // as many outline glyphs as possible by pushing them into the span_builder
        // and only if we encounter a different glyph, or we reach the very end of the
        // span to we push the actual outline paths into new_children. This way, we don't need
        // to create a new path for every glyph if we have many consecutive glyphs
        // with just outlines (which is the most common case).
        let mut span_builder = tiny_skia_path::PathBuilder::new();

        let variations = &span.variations;

        for glyph in &span.positioned_glyphs {
            if *limit_exceeded || !budget.should_continue() || !budget.charge_glyph_outline(1) {
                *limit_exceeded = true;
                return None;
            }
            let colr = fonts.colr(glyph.font, glyph.id, variations, resource_options, budget);
            if let Some(mut tree) = glyph_result(colr, limit_exceeded)? {
                push_outline_paths(
                    span,
                    &mut span_builder,
                    &mut new_children,
                    rendering_mode,
                    abs_transform,
                );
                if !span.visible {
                    set_group_visibility(&mut tree.root, false);
                }
                let mut group = Group {
                    transform: glyph.colr_transform(),
                    ..Group::empty()
                };
                // TODO: Probably need to update abs_transform of children? Same
                // for SVG and bitmap glyphs.
                group.children.push(Node::Group(Box::new(tree.root)));

                new_children.push(Node::Group(Box::new(group)));
            }
            // An SVG glyph. Will return the usvg node containing the glyph descriptions.
            else if let Some(mut node) = glyph_result(
                fonts.svg(glyph.font, glyph.id, resource_options, budget),
                limit_exceeded,
            )? {
                push_outline_paths(
                    span,
                    &mut span_builder,
                    &mut new_children,
                    rendering_mode,
                    abs_transform,
                );
                if !span.visible {
                    set_node_visibility(&mut node, false);
                }

                let mut group = Group {
                    transform: glyph.svg_transform(),
                    ..Group::empty()
                };
                group.children.push(node);

                new_children.push(Node::Group(Box::new(group)));
            }
            // A bitmap glyph.
            else if let Some(mut img) =
                glyph_result(fonts.raster(glyph.font, glyph.id, budget), limit_exceeded)?
            {
                push_outline_paths(
                    span,
                    &mut span_builder,
                    &mut new_children,
                    rendering_mode,
                    abs_transform,
                );
                img.image.visible = span.visible;

                let transform = if img.is_sbix {
                    glyph.sbix_transform(
                        img.x as f32,
                        img.y as f32,
                        img.bearing_x,
                        img.bearing_y,
                        img.pixels_per_em as f32,
                        img.image.size.height(),
                    )
                } else {
                    glyph.cbdt_transform(img.x as f32, img.y as f32, img.pixels_per_em as f32)
                };

                let mut group = Group {
                    transform,
                    ..Group::empty()
                };
                group.children.push(Node::Image(Box::new(img.image)));

                new_children.push(Node::Group(Box::new(group)));
            } else {
                let outline = glyph_result(
                    fonts.outline(glyph.font, glyph.id, variations, budget),
                    limit_exceeded,
                )?;

                if let Some(outline) = outline.and_then(|p| p.transform(glyph.outline_transform()))
                {
                    span_builder.push_path(&outline);
                }
            }
        }

        push_outline_paths(
            span,
            &mut span_builder,
            &mut new_children,
            rendering_mode,
            abs_transform,
        );

        if let Some(path) = span.line_through.as_ref() {
            let mut path = path.clone();
            path.rendering_mode = rendering_mode;
            new_children.push(Node::Path(path));
        }
    }

    let mut group = Group {
        id,
        ..Group::empty()
    };

    for child in new_children {
        group.children.push(child);
    }

    let stroke_bbox = group.stroke_bounding_box()?.to_non_zero_rect()?;
    Some((group, stroke_bbox))
}

fn glyph_result<T>(result: Result<T, crate::Error>, limit_exceeded: &mut bool) -> Option<T> {
    result.map_err(|_| *limit_exceeded = true).ok()
}
