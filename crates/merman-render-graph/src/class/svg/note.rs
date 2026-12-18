use merman_render_core::entities::decode_entities_minimal_cow;
use merman_render_core::text::{MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX, TextMeasurer, TextStyle};
use merman_render_core::{Bounds, LayoutNode};
use std::fmt::Write as _;
use std::time::Duration;

use super::ClassSvgNote;
use super::SvgDiagramId;
use super::bounds::{include_path_d, include_xywh};
use super::context::ClassEmitCheckpoint;
use super::label::{class_math_html_label, class_note_html_div_style};
use super::node::ClassNodeRenderPosition;
#[cfg(feature = "rough-svg")]
use super::rough::{
    class_rough_hachure_rect_paths, class_rough_rect_stroke_path_and_bounds,
    write_class_rough_backing, write_class_rough_hatch,
};
use super::{SvgOutput, escape_attr_display, fmt};
use merman_render_core::html::html_label_overflow_attr;
use merman_render_core::svg_output::timing::RenderTiming;

pub(super) struct ClassNoteRenderContext<'a> {
    pub relation_theme: &'a crate::class::ClassRelationThemePlan,
    #[cfg(feature = "native-compact")]
    pub note_ink: &'a str,
    pub diagram_id: SvgDiagramId<'a>,
    pub dom_id: &'a str,
    pub measurer: &'a dyn TextMeasurer,
    pub text_style: &'a TextStyle,
    pub line_height: f64,
    pub use_html_labels: bool,
    #[cfg(feature = "rough-svg")]
    pub uses_canonical_routes: bool,
    #[cfg(feature = "rough-svg")]
    pub rough_backing: bool,
    pub mermaid_config: &'a merman_model::presentation::PresentationConfig,
    pub math_renderer: Option<&'a (dyn merman_render_core::math::MathRenderer + Send + Sync)>,
    pub prepared_math: Option<&'a str>,
    pub look: &'a str,
    #[cfg(feature = "rough-svg")]
    pub hand_drawn_seed: merman_render_core::rough_svg::RoughRandomness,
    pub timing: RenderTiming,
    pub emit: ClassEmitCheckpoint<'a>,
}

pub(super) struct ClassNoteRenderState<'a, O: SvgOutput> {
    pub out: &'a mut O,
    pub content_bounds: &'a mut Option<Bounds>,
}

#[derive(Debug, Default, Clone, Copy)]
pub(super) struct ClassNoteRenderStats {
    pub notes_sanitize: Duration,
    pub path_bounds: Duration,
    pub path_bounds_calls: usize,
}

pub(super) fn render_class_note_node<O: SvgOutput>(
    state: ClassNoteRenderState<'_, O>,
    note: ClassSvgNote<'_>,
    layout_node: &LayoutNode,
    position: ClassNodeRenderPosition,
    ctx: &ClassNoteRenderContext<'_>,
) -> merman_render_core::Result<ClassNoteRenderStats> {
    let out = &mut *state.out;
    let content_bounds = &mut *state.content_bounds;
    let mut stats = ClassNoteRenderStats::default();

    let note_label_style = "text-align:left !important;white-space:nowrap !important";
    let note_src = note.text.trim();
    let note_text = decode_entities_minimal_cow(note_src);
    let svg_label =
        (!ctx.use_html_labels).then(|| crate::class::ClassSvgNoteLabel::new(&note_text));
    let (label_w_raw, label_h_raw) = if ctx.use_html_labels {
        match (layout_node.label_width, layout_node.label_height) {
            (Some(w), Some(h)) => (w, h),
            _ => {
                let metrics = crate::class::class_html_measure_note_metrics(
                    ctx.measurer,
                    ctx.text_style,
                    note_src,
                    ctx.mermaid_config,
                );
                (metrics.width, metrics.height)
            }
        }
    } else {
        let metrics = svg_label
            .as_ref()
            .expect("SVG note plan")
            .metrics(ctx.measurer, ctx.text_style);
        (metrics.width, metrics.height)
    };
    let label_w = label_w_raw.max(1.0);
    let label_h = if ctx.use_html_labels {
        label_h_raw.max(ctx.line_height).max(1.0)
    } else {
        label_h_raw.max(1.0)
    };
    let w = layout_node.width.max(1.0);
    let h = layout_node.height.max(1.0);
    let left = -w / 2.0;
    let top = -h / 2.0;
    let label_x = -label_w / 2.0;
    let label_y = if ctx.use_html_labels {
        -label_h / 2.0
    } else {
        -label_h / 2.0
            - svg_label
                .as_ref()
                .expect("SVG note plan")
                .bbox_y_offset(ctx.measurer, ctx.text_style)
    };
    let hand_drawn = ctx.look == "handDrawn";
    #[cfg(feature = "rough-svg")]
    let rough_seed = if ctx.uses_canonical_routes && hand_drawn {
        ctx.emit.work_meter.charge_emit_work(note.id.len())?;
        merman_render_core::rough_svg::element_randomness(
            &ctx.hand_drawn_seed,
            "class.note",
            note.id,
        )
    } else {
        ctx.hand_drawn_seed.clone()
    };
    include_xywh(
        content_bounds,
        position.node_bounds_tx + left,
        position.node_bounds_ty + top,
        w,
        h,
    );
    include_xywh(
        content_bounds,
        position.node_bounds_tx + label_x,
        position.node_bounds_ty + label_y,
        label_w,
        label_h,
    );
    let path_bounds_start = ctx.timing.start();
    let (note_fill, note_stroke) = ctx.relation_theme.note_paint();
    #[cfg(feature = "native-compact")]
    if let Some(mut scene) = ctx.emit.scene() {
        use super::compact::{OwnedPath, color, fill, stroke, unsupported};
        use merman_render_core::paint_scene::{
            ScenePaint, ScenePathCommand::*, SceneRole, SceneTextAnchor::Start,
        };
        if ctx.prepared_math.is_some() {
            return Err(unsupported("class-math-label"));
        }
        super::compact::plain(note_src)?;
        let bounds = kurbo::Rect::from_origin_size(
            (
                position.node_bounds_tx + left,
                position.node_bounds_ty + top,
            ),
            (w, h),
        );
        include_xywh(content_bounds, bounds.x0, bounds.y0, w, h);
        if let Some(s) = path_bounds_start {
            stats.path_bounds += s.elapsed();
            stats.path_bounds_calls += 1;
        }
        scene.begin(SceneRole::Note, Some(note.id));
        let fold = (w / 5.0).min(h / 4.0).min(8.0);
        let at = |x, y| [x, y];
        let crease = at(bounds.x1 - fold, bounds.y0 + fold);
        let fold_top = at(bounds.x1 - fold, bounds.y0);
        let fold_right = at(bounds.x1, bounds.y0 + fold);
        let outline = stroke(note_stroke, 1.3)?;
        scene.depth(bounds, 0.0);
        scene.path(OwnedPath {
            commands: vec![
                MoveTo(at(bounds.x0, bounds.y0)),
                LineTo(fold_top),
                LineTo(fold_right),
                LineTo(at(bounds.x1, bounds.y1)),
                LineTo(at(bounds.x0, bounds.y1)),
                Close,
                MoveTo(fold_top),
                LineTo(crease),
                LineTo(fold_right),
            ],
            paint: ScenePaint {
                fill: fill(note_fill)?,
                stroke: outline,
            },
            markers: [None; 2],
            window: None,
        });
        let origin = kurbo::Point::new(
            position.node_bounds_tx + label_x,
            position.node_bounds_ty + label_y,
        );
        let ink = color(ctx.note_ink)?;
        if let Some(label) = svg_label.as_ref() {
            scene.markdown(
                label.lines(),
                origin,
                Start,
                ctx.text_style,
                ink,
                ctx.measurer,
            )?;
        } else {
            let bounds = kurbo::Rect::from_origin_size(origin, (label_w, label_h));
            scene.html_text(note_src, bounds, Start, ctx.text_style, ink)?;
        }
        return Ok(stats);
    }
    #[cfg(not(feature = "rough-svg"))]
    let note_stroke_d = crate::rect_path(left, top, w, h);
    #[cfg(feature = "rough-svg")]
    let (note_fill_d, note_stroke_d) = if hand_drawn {
        class_rough_hachure_rect_paths(
            [left, top, w, h],
            note_fill,
            note_stroke,
            1.3,
            "0 0",
            ctx.emit.work_meter,
            &rough_seed,
            ctx.rough_backing,
            ctx.uses_canonical_routes,
        )
        .unwrap_or_else(|| {
            let (stroke_d, _) =
                class_rough_rect_stroke_path_and_bounds(left, top, w, h, &rough_seed);
            (String::new(), stroke_d)
        })
    } else {
        let (stroke_d, _) = class_rough_rect_stroke_path_and_bounds(left, top, w, h, &rough_seed);
        (String::new(), stroke_d)
    };
    include_path_d(
        content_bounds,
        &note_stroke_d,
        position.node_bounds_tx,
        position.node_bounds_ty,
    );
    if let Some(s) = path_bounds_start {
        stats.path_bounds += s.elapsed();
        stats.path_bounds_calls += 1;
    }

    let note_shape_style = format!("fill:{note_fill} !important;stroke:{note_stroke} !important");
    let note_node_class = if hand_drawn {
        "rough-node undefined"
    } else {
        "node undefined"
    };
    let note_data_look_attr = format!(r#" data-look="{}""#, escape_attr_display(ctx.look));
    let note_label_class = "label noteLabel";
    let mut note_shape = String::new();
    #[cfg(feature = "rough-svg")]
    if hand_drawn {
        note_shape.push_str(r#"<g class="basic label-container outer-path">"#);
        if ctx.rough_backing {
            write_class_rough_backing(&mut note_shape, left, top, w, h, note_fill, None);
        }
        write_class_rough_hatch(
            &mut note_shape,
            &note_fill_d,
            note_fill,
            ctx.rough_backing.then_some(note_stroke),
            None,
        );
        let _ = write!(
            &mut note_shape,
            r##"<path d="{}" stroke="{}" stroke-width="1.3" fill="none" stroke-dasharray="0 0"/></g>"##,
            escape_attr_display(&note_stroke_d),
            escape_attr_display(&note_stroke),
        );
    }
    if !hand_drawn {
        let _ = write!(
            &mut note_shape,
            r##"<g class="basic label-container outer-path"><path d="M{} {} L{} {} L{} {} L{} {}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path d="{}" stroke="{}" stroke-width="1.3" fill="none" stroke-dasharray="0 0" style="{}"/></g>"##,
            fmt(left),
            fmt(top),
            fmt(left + w),
            fmt(top),
            fmt(left + w),
            fmt(top + h),
            fmt(left),
            fmt(top + h),
            escape_attr_display(&note_fill),
            escape_attr_display(&note_shape_style),
            escape_attr_display(&note_stroke_d),
            escape_attr_display(&note_stroke),
            escape_attr_display(&note_shape_style),
        );
    }

    if ctx.use_html_labels {
        let note_div_style =
            class_note_html_div_style(label_w, MERMAID_CREATE_TEXT_DEFAULT_WIDTH_PX as i64);
        let _ = write!(out, r#"<g class="{}" id=""#, note_node_class);
        let _ = write!(out, "{}", ctx.diagram_id);
        ctx.emit.checkpoint()?;
        let _ = write!(
            out,
            r##"-{}"{} transform="translate({}, {})">{}<g class="{}" style="text-align:left !important;white-space:nowrap !important" transform="translate({}, {})"><rect/><foreignObject width="{}" height="{}"{}><div style="{}" xmlns="http://www.w3.org/1999/xhtml">"##,
            escape_attr_display(ctx.dom_id),
            note_data_look_attr,
            fmt(position.node_tx),
            fmt(position.node_ty),
            note_shape,
            note_label_class,
            fmt(label_x),
            fmt(label_y),
            fmt(label_w),
            fmt(label_h),
            html_label_overflow_attr(true, label_w, label_h),
            escape_attr_display(&note_div_style),
        );
        super::label::open_class_note_label(out, note_label_style);
        let sanitize_start = ctx.timing.start();
        let note_html = if let Some(math) = ctx.prepared_math {
            std::borrow::Cow::Borrowed(math)
        } else if let Some(math_html) =
            class_math_html_label(note_src, Some(ctx.mermaid_config), ctx.math_renderer)
        {
            std::borrow::Cow::Owned(math_html)
        } else {
            let html = crate::class::class_note_html_fragment(note_src, ctx.mermaid_config);
            std::borrow::Cow::Owned(format!("<p>{html}</p>"))
        };
        if let Some(s) = sanitize_start {
            stats.notes_sanitize += s.elapsed();
        }
        out.push_str(&note_html);
        out.push_str("</span></div></foreignObject></g></g>");
    } else {
        let _ = write!(out, r#"<g class="{}" id=""#, note_node_class);
        let _ = write!(out, "{}", ctx.diagram_id);
        ctx.emit.checkpoint()?;
        let _ = write!(
            out,
            r##"-{}"{} transform="translate({}, {})">{}<g class="{}" style="{}" transform="translate({}, {})"><rect/><g><rect class="background" style="stroke: none"/>"##,
            escape_attr_display(ctx.dom_id),
            note_data_look_attr,
            fmt(position.node_tx),
            fmt(position.node_ty),
            note_shape,
            note_label_class,
            escape_attr_display(&note_label_style),
            fmt(label_x),
            fmt(label_y),
        );
        merman_render_core::text::svg_label::write_svg_markdown_word_lines_with_style(
            out,
            svg_label.as_ref().expect("SVG note plan").lines(),
            Some(note_label_style),
            merman_render_core::text::inline_html::SvgTextEntityMode::DecodedModel,
        );
        out.push_str("</g></g></g>");
    }

    Ok(stats)
}
