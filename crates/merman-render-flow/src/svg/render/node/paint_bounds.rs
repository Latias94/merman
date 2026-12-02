//! Paint extents from the shape fragment just written by the Shoal node renderer.

use std::borrow::Cow;

use kurbo::{BezPath, Cap, Join, Rect, Shape, Stroke, StrokeOpts, Vec2};
use merman_model::OperationPhase;
use merman_render_core::{
    Bounds, Result,
    mermaid_style::visit_parsed_style_declarations,
    number_format::canonicalize_number,
    svg_bounds::svg_path_bounds_from_d,
    svg_scan::{
        SvgTagScanner, end_tag_name, extract_exact_quoted_attr as attr, is_non_rendering_container,
        start_tag_name,
    },
    theme_svg::NEO_SHADOW_OFFSET_PX,
};

use crate::{
    style::node::stroke::{NodeStrokeClassStyles, NodeStrokeScope, NodeStrokeSources},
    svg::types::FlowchartRenderCtx,
};

pub(in crate::svg) struct NodePaintBounds<'a> {
    bounds: Option<Rect>,
    css_shadow_offset: f64,
    stroke_width: f64,
    small_shadow: String,
    shadow: String,
    class_styles: NodeStrokeClassStyles<'a>,
    root_scope: NodeStrokeScope,
    frames: Vec<PaintFrame>,
}

impl<'a> NodePaintBounds<'a> {
    pub(in crate::svg) fn new(ctx: &FlowchartRenderCtx<'a>) -> Result<Self> {
        let scope = ctx.document_ids().scope();
        let mut class_styles = NodeStrokeClassStyles::new(ctx.class_defs);
        let root_scope = class_styles.root(ctx.compatibility, |units| {
            ctx.work_meter.charge_emit_work(units).map_err(Into::into)
        })?;
        Ok(Self {
            bounds: None,
            css_shadow_offset: builtin_shadow_offset(&ctx.compatibility.drop_shadow),
            stroke_width: number(&ctx.compatibility.stroke_width)
                .unwrap_or(f64::from(ctx.node_stroke_width)),
            small_shadow: format!("url(#{})", scope.drop_shadow_small()),
            shadow: format!("url(#{})", scope.drop_shadow()),
            class_styles,
            root_scope,
            frames: Vec::new(),
        })
    }

    pub(in crate::svg) fn include(&mut self, bounds: Rect) {
        include(&mut self.bounds, bounds);
    }

    pub(in crate::svg) fn finish(self) -> Option<Bounds> {
        self.bounds.map(|bounds| Bounds {
            min_x: bounds.x0,
            min_y: bounds.y0,
            max_x: bounds.x1,
            max_y: bounds.y1,
        })
    }

    pub(super) fn include_rectangle(
        &mut self,
        ctx: &FlowchartRenderCtx<'_>,
        rect: Rect,
        at: Vec2,
        style: &str,
        suppress_look_filter: bool,
        wrapper: super::helpers::NodeWrapperClasses<'_>,
    ) -> Result<()> {
        ctx.work_meter
            .charge_emit_work(1 + style.len().div_ceil(32))?;
        let [x, y, width, height] =
            [rect.x0, rect.y0, rect.width(), rect.height()].map(canonicalize_number);
        if width > 0.0 || height > 0.0 {
            let (inline, shadow) = shape_effects(style, self.css_shadow_offset, |value| {
                self.filter_offset(value)
            });
            let parent = self.class_styles.child(
                self.root_scope,
                wrapper.names(),
                NodeStrokeSources::default(),
                ctx.compatibility,
                |units| ctx.work_meter.charge_emit_work(units).map_err(Into::into),
            )?;
            let mut sources = parent.terminal("rect", ctx.compatibility.html_labels);
            sources.compatibility(&ctx.compatibility.node_border, self.stroke_width);
            sources.merge(inline);
            let pen = sources.resolve(parent).pen(self.stroke_width);
            let radius = pen.width / 2.0;
            let rect = Rect::new(x, y, x + width, y + height).inflate(radius, radius);
            self.include(with_shadow(
                rect + at,
                if suppress_look_filter { 0.0 } else { shadow },
            ));
        }
        Ok(())
    }

    pub(in crate::svg) fn include_node(
        &mut self,
        ctx: &FlowchartRenderCtx<'_>,
        svg: &str,
        root: Vec2,
    ) -> Result<()> {
        let work = ctx.work_meter;
        // The fragment is already admitted by the SVG sink. Meter the local scan and the
        // separate bounds evaluation of each contour that can contribute paint.
        work.charge_emit_work(svg.len().div_ceil(32))?;
        let mut checkpoint = || work.checkpoint(OperationPhase::Emit);
        let mut tags = SvgTagScanner::new(svg);
        self.frames.push(PaintFrame {
            translate: root,
            stroke_scope: self.root_scope,
            ..PaintFrame::default()
        });
        while let Some(tag) = tags.next_with_checkpoints(&mut checkpoint)? {
            let raw = tag.raw();
            let Some(name) = start_tag_name(raw) else {
                if matches!(end_tag_name(raw), Some("g" | "a")) && self.frames.len() > 1 {
                    let frame = self.frames.pop().unwrap();
                    if let Some(bounds) = frame.bounds {
                        include(
                            &mut self.frames.last_mut().unwrap().bounds,
                            with_shadow(bounds, frame.shadow_offset),
                        );
                    }
                }
                continue;
            };
            let class = decoded_attr(raw, "class");
            let has_class = |class_name| class.split_ascii_whitespace().any(|c| c == class_name);
            if is_non_rendering_container(name)
                || matches!(name, "text" | "foreignObject" | "svg")
                || (has_class("label") && attr(raw, "data-et") != Some("node"))
                || attr(raw, "visibility") == Some("hidden")
                || attr(raw, "opacity") == Some("0")
            {
                // Labels are already measured and definition geometry does not paint here.
                let _ = tags.matching_end_with_checkpoints(tag, &mut checkpoint)?;
                continue;
            }
            if attr(raw, "clip-path").is_some_and(|clip| clip.contains("-rough-fill-")) {
                // The backing contour already bounds the clipped hatch.
                continue;
            }

            let parent = *self.frames.last().unwrap();
            let styled_node = parent.styled_node || has_class("node");
            let anchor = parent.anchor || has_class("anchor");
            let neo_node =
                parent.neo_node || (has_class("node") && attr(raw, "data-look") == Some("neo"));
            let translate = parent.translate + translation(attr(raw, "transform"));
            let default_shadow = if parent.neo_node
                && (has_class("outer-path")
                    || has_class("icon-neo")
                    || matches!(name, "rect" | "circle" | "polygon"))
            {
                self.css_shadow_offset
            } else {
                0.0
            };
            let shadow_offset = attr(raw, "filter")
                .filter(|_| default_shadow == 0.0)
                .map_or(default_shadow, |value| self.filter_offset(value));
            let style = decoded_attr(raw, "style");
            let (inline, shadow_offset) =
                shape_effects(&style, shadow_offset, |value| self.filter_offset(value));
            if matches!(name, "g" | "a") {
                if !tag.is_self_closing() {
                    let stroke_scope = self.class_styles.child(
                        parent.stroke_scope,
                        class.split_ascii_whitespace(),
                        inline,
                        ctx.compatibility,
                        |units| work.charge_emit_work(units).map_err(Into::into),
                    )?;
                    self.frames.push(PaintFrame {
                        translate,
                        styled_node,
                        neo_node,
                        anchor,
                        stroke_scope,
                        shadow_offset,
                        bounds: None,
                    });
                }
                continue;
            }
            let mut sources = parent
                .stroke_scope
                .terminal(name, ctx.compatibility.html_labels);
            sources.presentation(
                attr(raw, "stroke"),
                attr(raw, "stroke-width").and_then(number),
            );
            if parent.anchor && name == "path" && !parent.neo_node {
                sources.compatibility(&ctx.compatibility.line_color, 0.0);
            } else if parent.styled_node && has_class("collapsed-separator") {
                sources.compatibility(&ctx.compatibility.cluster_border, 0.75);
            } else if parent.styled_node
                && matches!(name, "rect" | "circle" | "ellipse" | "polygon" | "path")
            {
                let width = if name == "rect" && has_class("text") {
                    0.0
                } else {
                    self.stroke_width
                };
                let stroke = if has_class("collapsed-indicator") {
                    "none"
                } else {
                    &ctx.compatibility.node_border
                };
                sources.compatibility(stroke, width);
            }
            sources.merge(inline);
            let pen = sources.resolve(parent.stroke_scope).pen(self.stroke_width);
            if let Some(bounds) = shape_bounds(ctx, name, raw, &pen)? {
                include(
                    &mut self.frames.last_mut().unwrap().bounds,
                    with_shadow(bounds + translate, shadow_offset),
                );
            }
        }
        if let Some(bounds) = self.frames.pop().and_then(|frame| frame.bounds) {
            self.include(bounds);
        }
        self.frames.clear();
        Ok(())
    }

    fn filter_offset(&self, filter: &str) -> f64 {
        let normalized = unquote_url_filter(filter);
        if normalized == self.shadow {
            NEO_SHADOW_OFFSET_PX
        } else if normalized == self.small_shadow {
            2.0
        } else {
            css_drop_shadow_offset(filter)
        }
    }
}

fn shape_effects(
    style: &str,
    mut shadow: f64,
    filter_offset: impl Fn(&str) -> f64,
) -> (NodeStrokeSources, f64) {
    let mut stroke = NodeStrokeSources::default();
    visit_parsed_style_declarations(style, |declaration| {
        if declaration.property() == "filter" {
            shadow = filter_offset(declaration.value());
        }
        stroke.observe_inline(declaration);
    });
    (stroke, shadow)
}

#[derive(Clone, Copy, Default)]
struct PaintFrame {
    translate: Vec2,
    styled_node: bool,
    neo_node: bool,
    anchor: bool,
    stroke_scope: NodeStrokeScope,
    shadow_offset: f64,
    bounds: Option<Rect>,
}

fn decoded_attr<'a>(tag: &'a str, name: &str) -> Cow<'a, str> {
    let raw = attr(tag, name).unwrap_or_default();
    quick_xml::escape::unescape(raw).unwrap_or(Cow::Borrowed(raw))
}

fn shape_bounds(
    ctx: &FlowchartRenderCtx<'_>,
    name: &str,
    tag: &str,
    pen: &Stroke,
) -> Result<Option<Rect>> {
    let coord = |name| attr(tag, name).and_then(number).unwrap_or_default();
    let half_stroke = pen.width / 2.0;
    let bounds = match name {
        "rect" => {
            let (x, y) = (coord("x"), coord("y"));
            Rect::new(x, y, x + coord("width"), y + coord("height"))
        }
        "circle" | "ellipse" => {
            let (cx, cy) = (coord("cx"), coord("cy"));
            let (rx, ry) = if name == "circle" {
                (coord("r"), coord("r"))
            } else {
                (coord("rx"), coord("ry"))
            };
            Rect::new(cx - rx, cy - ry, cx + rx, cy + ry)
        }
        "line" => Rect::from_points((coord("x1"), coord("y1")), (coord("x2"), coord("y2"))),
        "path" => {
            let Some(d) = attr(tag, "d") else {
                return Ok(None);
            };
            ctx.work_meter.charge_emit_work(d.len().div_ceil(8))?;
            if pen.width > 0.0
                && pen.join == Join::Miter
                && d.len() <= 4096
                && let Ok(path) = BezPath::from_svg(d)
                && path.elements().len() > 1
            {
                let bounds = path.bounding_box();
                let outline = kurbo::stroke(
                    path.elements().iter().copied(),
                    &pen.clone().with_caps(Cap::Butt),
                    &StrokeOpts::default(),
                    0.01,
                );
                let combined = bounds
                    .inflate(half_stroke, half_stroke)
                    .union(outline.bounding_box());
                return Ok((combined.width() > 0.0 || combined.height() > 0.0).then_some(combined));
            }
            let Some(path) = svg_path_bounds_from_d(d) else {
                return Ok(None);
            };
            Rect::new(path.min_x, path.min_y, path.max_x, path.max_y)
        }
        "polygon" | "polyline" => {
            let Some(points) = attr(tag, "points") else {
                return Ok(None);
            };
            ctx.work_meter.charge_emit_work(points.len().div_ceil(8))?;
            let mut points = svgtypes::PointsParser::from(points);
            let Some(first) = points.next() else {
                return Ok(None);
            };
            let mut path = BezPath::new();
            path.move_to(first);
            for point in points {
                path.line_to(point);
            }
            if name == "polygon" {
                path.close_path();
            }
            let bounds = path.bounding_box();
            // Acute Neo polygon tips have miter joins that extend beyond the stroke radius.
            if pen.width > 0.0 && path.elements().len() > 1 {
                let outline = kurbo::stroke(
                    path.elements().iter().copied(),
                    &pen.clone().with_caps(Cap::Butt),
                    &StrokeOpts::default(),
                    0.01,
                );
                return Ok(Some(bounds.union(outline.bounding_box())));
            }
            bounds
        }
        _ => return Ok(None),
    };
    Ok((bounds.width() > 0.0 || bounds.height() > 0.0)
        .then(|| bounds.inflate(half_stroke, half_stroke)))
}

fn number(value: &str) -> Option<f64> {
    value
        .trim()
        .trim_end_matches("px")
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

fn translation(value: Option<&str>) -> Vec2 {
    let Some(coords) = value
        .and_then(|value| value.strip_prefix("translate("))
        .and_then(|value| value.strip_suffix(')'))
    else {
        return Vec2::ZERO;
    };
    let mut coords = coords.split([',', ' ']).filter_map(number);
    Vec2::new(
        coords.next().unwrap_or_default(),
        coords.next().unwrap_or_default(),
    )
}

fn with_shadow(bounds: Rect, offset: f64) -> Rect {
    bounds.union(bounds + Vec2::new(offset, offset))
}

fn unquote_url_filter(filter: &str) -> std::borrow::Cow<'_, str> {
    let trimmed = filter.trim();
    if let Some(inner) = trimmed
        .strip_prefix("url(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let inner = inner.trim();
        let unquoted = inner
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .or_else(|| inner.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')));
        if let Some(unquoted) = unquoted {
            return std::borrow::Cow::Owned(format!("url({unquoted})"));
        }
    }
    std::borrow::Cow::Borrowed(trimmed)
}

fn builtin_shadow_offset(filter: &str) -> f64 {
    match unquote_url_filter(filter).as_ref() {
        "url(#drop-shadow)" => NEO_SHADOW_OFFSET_PX,
        "url(#drop-shadow-small)" => 2.0,
        _ => css_drop_shadow_offset(filter),
    }
}

fn css_drop_shadow_offset(filter: &str) -> f64 {
    let Some(rest) = filter.trim().strip_prefix("drop-shadow(") else {
        return 0.0;
    };
    let Some(args) = rest.strip_suffix(')') else {
        return 0.0;
    };
    let mut lengths = args.split_whitespace().filter_map(number);
    let dx = lengths.next().unwrap_or(0.0).max(0.0);
    let dy = lengths.next().unwrap_or(0.0).max(0.0);
    let blur = lengths.next().unwrap_or(0.0).max(0.0);
    dx.max(dy) + blur * 3.0
}

fn include(bounds: &mut Option<Rect>, rect: Rect) {
    if rect.is_finite() {
        *bounds = Some(bounds.map_or(rect, |bounds| bounds.union(rect)));
    }
}
