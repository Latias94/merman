//! Paint extents from the shape fragment just written by the Shoal node renderer.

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

use crate::svg::types::FlowchartRenderCtx;

pub(in crate::svg) struct NodePaintBounds {
    bounds: Option<Rect>,
    css_shadow_offset: f64,
    stroke_width: f64,
    small_shadow: String,
    shadow: String,
    frames: Vec<PaintFrame>,
}

impl NodePaintBounds {
    pub(in crate::svg) fn new(ctx: &FlowchartRenderCtx<'_>) -> Self {
        let scope = ctx.document_ids().scope();
        Self {
            bounds: None,
            css_shadow_offset: builtin_shadow_offset(&ctx.compatibility.drop_shadow),
            stroke_width: number(&ctx.compatibility.stroke_width)
                .unwrap_or(f64::from(ctx.node_stroke_width)),
            small_shadow: format!("url(#{})", scope.drop_shadow_small()),
            shadow: format!("url(#{})", scope.drop_shadow()),
            frames: Vec::new(),
        }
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
    ) -> Result<()> {
        ctx.work_meter
            .charge_emit_work(1 + style.len().div_ceil(32))?;
        let [x, y, width, height] =
            [rect.x0, rect.y0, rect.width(), rect.height()].map(canonicalize_number);
        if width > 0.0 || height > 0.0 {
            let (pen, shadow) =
                shape_effects(style, self.stroke_width, self.css_shadow_offset, |value| {
                    self.filter_offset(value)
                });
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
            let class = attr(raw, "class").unwrap_or_default();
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
            let stroke_width = if parent.styled_node && !matches!(name, "line" | "polyline") {
                self.stroke_width
            } else if attr(raw, "stroke").is_some_and(|stroke| stroke != "none") {
                attr(raw, "stroke-width").and_then(number).unwrap_or(1.0)
            } else {
                0.0
            };
            let (pen, shadow_offset) = shape_effects(
                attr(raw, "style").unwrap_or_default(),
                stroke_width,
                shadow_offset,
                |value| self.filter_offset(value),
            );
            if matches!(name, "g" | "a") {
                if !tag.is_self_closing() {
                    self.frames.push(PaintFrame {
                        translate,
                        styled_node,
                        neo_node,
                        shadow_offset,
                        bounds: None,
                    });
                }
                continue;
            }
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
    stroke_width: f64,
    mut shadow: f64,
    filter_offset: impl Fn(&str) -> f64,
) -> (Stroke, f64) {
    let mut pen = Stroke::new(stroke_width)
        .with_join(Join::Miter)
        .with_miter_limit(4.0);
    let mut stroke = true;
    visit_parsed_style_declarations(style, |declaration| {
        let value = declaration.value();
        match declaration.property() {
            "filter" => shadow = filter_offset(value),
            "stroke" => stroke = !value.eq_ignore_ascii_case("none"),
            "stroke-width" => {
                if let Some(width) = declaration.analysis().absolute_length_or_number_px() {
                    pen.width = width;
                }
            }
            "stroke-linejoin" => {
                pen.join = match value {
                    "round" => Join::Round,
                    "bevel" => Join::Bevel,
                    _ => Join::Miter,
                };
            }
            "stroke-miterlimit" => {
                if let Some(limit) = number(value).filter(|limit| *limit >= 1.0) {
                    pen.miter_limit = limit;
                }
            }
            _ => {}
        }
    });
    pen.width = if stroke { pen.width.max(0.0) } else { 0.0 };
    (pen, shadow)
}

#[derive(Clone, Copy, Default)]
struct PaintFrame {
    translate: Vec2,
    styled_node: bool,
    neo_node: bool,
    shadow_offset: f64,
    bounds: Option<Rect>,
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
