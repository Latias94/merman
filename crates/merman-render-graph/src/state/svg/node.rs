use super::*;
use crate::state::measure::state_leaf_label_width;
use merman_render_core::svg_security::{
    normalize_mermaid_tooltip_attribute, prepare_mermaid_navigation_href,
};
use merman_render_core::theme_svg::edge_label_background::text_ink_style;

pub(super) fn normalized_rounded_rect_radius(w: f64, h: f64, radius: f64) -> f64 {
    let max_radius = (w.abs() / 2.0).min(h.abs() / 2.0);
    if !radius.is_finite() || !max_radius.is_finite() || max_radius <= 0.0 {
        0.0
    } else {
        radius.clamp(0.0, max_radius)
    }
}
pub(super) fn state_choice_points(w: f64, h: f64) -> [(f64, f64); 4] {
    [
        (0.0, h / 2.0),
        (w / 2.0, 0.0),
        (0.0, -h / 2.0),
        (-w / 2.0, 0.0),
    ]
}
#[cfg(not(feature = "rough-svg"))]
fn plain_circle(radius: f64) -> String {
    format!("M{radius} 0A{radius} {radius} 0 1 0 -{radius} 0A{radius} {radius} 0 1 0 {radius} 0Z")
}
#[cfg(feature = "rough-svg")]
fn rounded_rect_rough_cache_key(
    w: f64,
    h: f64,
    radius: f64,
    seed: roughr::core::RoughJsSeed,
) -> StateRoughCacheKey {
    let radius = super::roughjs::normalized_rounded_rect_radius(w, h, radius);
    StateRoughCacheKey {
        tag: 6,
        a: w.to_bits(),
        b: h.to_bits(),
        c: radius.to_bits(),
        seed,
    }
}

#[cfg(feature = "rough-svg")]
fn note_rough_cache_key(
    w: f64,
    h: f64,
    radius: f64,
    seed: roughr::core::RoughJsSeed,
) -> StateRoughCacheKey {
    let radius = super::roughjs::normalized_rounded_rect_radius(w, h, radius);
    StateRoughCacheKey {
        tag: 5,
        a: w.to_bits(),
        b: h.to_bits(),
        c: radius.to_bits(),
        seed,
    }
}

pub(super) fn state_rect_style(style: &str, radius: Option<f64>) -> std::borrow::Cow<'_, str> {
    match radius {
        Some(radius) => std::borrow::Cow::Owned(format!(
            "{}{}rx:{}px;ry:{}px;",
            style,
            if style.is_empty() || style.ends_with(';') {
                ""
            } else {
                ";"
            },
            fmt_display(radius.max(0.0)),
            fmt_display(radius.max(0.0)),
        )),
        None => std::borrow::Cow::Borrowed(style),
    }
}

pub(super) fn state_node_class(node: &StateSvgNode) -> String {
    if node.css_classes.trim().is_empty() {
        "node".to_string()
    } else {
        format!("node {}", node.css_classes)
    }
}

/// The foreground rectangle and its depth mask share one body presentation.
pub(super) struct StateRectBody<'a> {
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) radius: f64,
    style: &'a str,
    radius_override: Option<f64>,
}

impl<'a> StateRectBody<'a> {
    pub(super) fn new(
        layout: &LayoutNode,
        style: Option<&'a crate::state::StateNodeStylePlan>,
        compatibility: &crate::state::StateCompatibilityPlan,
    ) -> Self {
        let radius = style.and_then(crate::state::StateNodeStylePlan::radius_override);
        Self {
            width: layout.width.max(1.0),
            height: layout.height.max(1.0),
            radius: radius.unwrap_or(compatibility.rect_radius).max(0.0),
            style: style
                .map(crate::state::StateNodeStylePlan::shape_style_attr)
                .unwrap_or_default(),
            radius_override: radius,
        }
    }

    pub(super) fn write(&self, out: &mut impl SvgOutput, filter: Option<&str>) {
        let _ = write!(
            out,
            r#"<rect class="basic label-container" style="{}""#,
            escape_attr_display(&state_rect_style(self.style, self.radius_override)),
        );
        if let Some(filter) = filter {
            let _ = write!(out, r#" filter="{}""#, escape_attr_display(filter));
        }
        let _ = write!(
            out,
            r#" rx="{}" ry="{}" x="{}" y="{}" width="{}" height="{}"/>"#,
            fmt_display(self.radius),
            fmt_display(self.radius),
            fmt_display(-self.width / 2.0),
            fmt_display(-self.height / 2.0),
            fmt_display(self.width),
            fmt_display(self.height),
        );
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "The SVG writer takes geometry, resolved styles, and terminal evidence separately."
)]
pub(super) fn render_state_node_svg(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    node_id: &str,
    origin_x: f64,
    origin_y: f64,
    timing: super::timing::RenderTiming,
    details: &mut StateRenderDetails,
    viewport: &mut StateViewport<'_>,
) -> Result<()> {
    let Some(node) = ctx.nodes_by_id.get(node_id).copied() else {
        return Ok(());
    };
    let Some(ln) = ctx.layout_nodes_by_id.get(node_id).copied() else {
        return Ok(());
    };
    if ln.is_cluster {
        return Ok(());
    }

    let cx = ln.x - origin_x;
    let cy = ln.y - origin_y;
    let offset = state_svg_offset(cx, cy);
    let w = ln.width.max(1.0);
    let h = ln.height.max(1.0);

    let emits_svg = viewport.emits_svg();
    let node_class = if emits_svg {
        state_node_class(node)
    } else {
        String::new()
    };
    let node_dom_id = state_scoped_dom_id(ctx, &node.dom_id);
    let data_look = state_data_look(ctx);
    let effective_look = state_effective_look(ctx);
    #[cfg(not(feature = "rough-svg"))]
    let closed_rough_outline = "";
    #[cfg(feature = "rough-svg")]
    let closed_rough_outline = if ctx.uses_shoal_hand_drawn() {
        r#" class="merman-rough-outline""#
    } else {
        ""
    };
    let overflow = |width, height| html_label_overflow_attr(true, width, height);
    let node_style = ctx.style_plan.node(node_id);
    let compatibility = ctx.style_plan.compatibility();
    let node_text_style = node_style
        .map(crate::state::StateNodeStylePlan::text_style)
        .unwrap_or_else(|| ctx.style_plan.base_text_style());
    let shape_style_attr = node_style
        .map(crate::state::StateNodeStylePlan::shape_style_attr)
        .unwrap_or_default();
    let fill_path_style_attr = node_style
        .map(crate::state::StateNodeStylePlan::fill_path_style_attr)
        .unwrap_or_default();
    let stroke_path_style_attr = node_style
        .map(crate::state::StateNodeStylePlan::stroke_path_style_attr)
        .unwrap_or_default();
    let text_style_attr = node_style
        .map(crate::state::StateNodeStylePlan::label_style_attr)
        .unwrap_or_default();
    let default_ink = if ctx.html_labels {
        &compatibility.state_label_color
    } else {
        &compatibility.text_color
    };
    let adaptive_ink = composite_paint::authored_label_ink(ctx, node_style, default_ink);
    let adapted_style = if emits_svg {
        text_ink_style(text_style_attr, adaptive_ink, ctx.html_labels)
    } else {
        std::borrow::Cow::Borrowed("")
    };
    let text_style_attr = adapted_style.as_ref();
    let div_style_prefix = node_style
        .map(crate::state::StateNodeStylePlan::div_style_prefix)
        .unwrap_or_default();
    let fill_override = node_style.and_then(crate::state::StateNodeStylePlan::fill_override);
    let stroke_override = node_style.and_then(crate::state::StateNodeStylePlan::stroke_override);
    let stroke_width_override =
        node_style.and_then(crate::state::StateNodeStylePlan::stroke_width_override);
    let radius_override = node_style.and_then(crate::state::StateNodeStylePlan::radius_override);
    let padding_override = node_style.and_then(crate::state::StateNodeStylePlan::padding_override);
    let neo_path_width = (viewport.is_painted() && data_look == "neo").then(|| {
        stroke_width_override
            .unwrap_or_else(|| state_paint_stroke_width(&compatibility.neo_stroke_width_px))
    });
    let rough_widths = |attribute_width| {
        [
            neo_path_width.unwrap_or(0.0),
            neo_path_width.unwrap_or(attribute_width),
        ]
    };

    let small_shadow_attr = if emits_svg
        && matches!(node.shape.as_str(), "stateStart" | "stateEnd")
        && w < 25.0
        && compatibility.node_shadow
        && data_look != "handDrawn"
    {
        format!(
            r#" style="filter:url(#{}-drop-shadow-small)""#,
            escape_attr_display(ctx.diagram_id)
        )
    } else {
        String::new()
    };

    let mut link_open = String::new();
    let mut link_close = String::new();
    let mut node_attrs = String::new();
    if emits_svg && let Some(links) = ctx.links.get(node_id) {
        let mut push_link = |link: &StateSvgLink| {
            let title_attr = if link.tooltip.is_empty() {
                String::new()
            } else {
                let tooltip = if ctx.security_level_loose {
                    link.tooltip.as_str()
                } else {
                    normalize_mermaid_tooltip_attribute(&link.tooltip)
                };
                format!(r#" title="{}""#, escape_attr(tooltip))
            };
            if !title_attr.is_empty() {
                node_attrs = title_attr.clone();
            }

            if let Some(href) = prepare_mermaid_navigation_href(&link.url, ctx.navigation_security)
            {
                let target_attr = if ctx.security_level_loose {
                    r#" target="_blank""#
                } else {
                    ""
                };
                link_open.push_str(&format!(
                    r#"<a xlink:href="{}"{}{}>"#,
                    href.as_serialized_str(),
                    target_attr,
                    title_attr
                ));
            } else {
                link_open.push_str(&format!(r#"<a{}>"#, title_attr));
            }
            link_close.push_str("</a>");
        };

        match links {
            StateSvgLinks::One(link) => push_link(link),
            StateSvgLinks::Many(links) => {
                for link in links {
                    push_link(link);
                }
            }
        }
    }
    out.push_str(&link_open);
    if emits_svg && ctx.uses_canonical_routes() {
        let _ = write!(
            node_attrs,
            r#" data-et="node" data-id="{}""#,
            escape_attr_display(node_id),
        );
    }

    #[cfg(feature = "rough-svg")]
    let rough = ctx.rough_geometry("state.node", node_id)?;
    match node.shape.as_str() {
        "stateStart" => {
            #[cfg(feature = "rough-svg")]
            if effective_look == "handDrawn" {
                let key = StateRoughCacheKey {
                    tag: 7,
                    a: 14.0f64.to_bits(),
                    b: 0,
                    c: 0,
                    seed: rough.randomness.seed(),
                };
                let rough_start = timing.start();
                if timing.is_enabled() {
                    details.leaf_roughjs_calls += 1;
                    details.leaf_roughjs_unique.insert(key);
                }
                let path_d = ctx.rough_cache.get_or_build_circle(key, || {
                    rough
                        .rough_start_circle_path(14.0)
                        .unwrap_or_else(|| "M0,0".to_string())
                });
                if let Some(start) = rough_start {
                    details.leaf_nodes_roughjs += start.elapsed();
                }
                let surface = compatibility
                    .node_shape_surface(node, crate::state::StateNodeKind::Special)
                    .expect("State start node must have a compatibility surface");
                let compatibility_fill = compatibility.terminal_paint_css(
                    surface,
                    crate::state::StateTerminalPaintProperty::Fill,
                    ctx.diagram_id,
                );
                let compatibility_stroke = compatibility.terminal_paint_css(
                    surface,
                    crate::state::StateTerminalPaintProperty::Stroke,
                    ctx.diagram_id,
                );
                let fill = fill_override.unwrap_or(compatibility_fill.as_ref());
                let stroke = stroke_override.unwrap_or(compatibility_stroke.as_ref());
                let stroke_width = stroke_width_override
                    .unwrap_or_else(|| compatibility.terminal_stroke_width_value(surface))
                    .max(0.0);
                viewport.include_path(&path_d, offset, stroke_width)?;
                let fill_style = escape_attr(fill_path_style_attr);
                let stroke_style = escape_attr(stroke_path_style_attr);
                let _g_emit = detail_guard(timing, &mut details.leaf_nodes_emit);
                let _ = write!(
                    out,
                    r##"<g class="node default" id="{}" data-look="{}" transform="translate({}, {})"{}><g class="outer-path"><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/></g></g>"##,
                    node_dom_id,
                    escape_attr_display(data_look),
                    fmt_display(cx),
                    fmt_display(cy),
                    node_attrs,
                    path_d.as_str(),
                    escape_attr_display(fill),
                    fill_style,
                    path_d.as_str(),
                    escape_attr_display(stroke),
                    fmt_display(stroke_width),
                    stroke_style,
                );
                drop(_g_emit);
                out.push_str(&link_close);
                return Ok(());
            }
            viewport.include_rect(
                state_svg_rect(-7.0, -7.0, 14.0, 14.0) + offset,
                stroke_width_override.unwrap_or(1.0) / 2.0,
            )?;
            #[cfg(feature = "native-compact")]
            if let Some((scene, origin)) = viewport.scene_origin() {
                use super::compact;
                use crate::state::{StateNodeKind, StateTerminalSurface};
                let surface = compatibility
                    .node_shape_surface(node, StateNodeKind::Special)
                    .unwrap_or(StateTerminalSurface::SpecialStartClassic);
                let paint = compact::surface_paint(ctx, surface, node_style)?;
                return scene.push(
                    ctx,
                    Some(node_id),
                    compact::SceneRole::Node,
                    origin + offset,
                    vec![compact::circle(7.0, paint)],
                    None,
                );
            }
            let mut semantic_style = String::new();
            if !small_shadow_attr.is_empty() {
                let _ = write!(
                    semantic_style,
                    ";filter:url(#{}-drop-shadow-small)",
                    ctx.diagram_id
                );
            }
            let _g_emit = detail_guard(timing, &mut details.leaf_nodes_emit);
            let _ = write!(
                out,
                r#"<g class="node default" id="{}" data-look="{}" transform="translate({}, {})"{}><circle class="state-start" r="7" width="14" height="14" style="{}"/></g>"#,
                node_dom_id,
                escape_attr_display(data_look),
                fmt_display(cx),
                fmt_display(cy),
                node_attrs,
                escape_attr_display(&semantic_style)
            );
            drop(_g_emit);
        }
        "stateEnd" => {
            #[cfg(feature = "native-compact")]
            if viewport.scene.is_some() {
                use super::compact;
                use crate::state::{StateNodeKind, StateTerminalSurface};
                let surface = compatibility
                    .node_shape_surface(node, StateNodeKind::Special)
                    .unwrap_or(StateTerminalSurface::SpecialEndOuterClassic);
                let outer = compact::surface_paint(ctx, surface, node_style)?;
                let inner = compact::surface_paint(
                    ctx,
                    StateTerminalSurface::SpecialEndInnerClassic,
                    None,
                )?;
                viewport.include_rect(
                    state_svg_rect(-7.0, -7.0, 14.0, 14.0) + offset,
                    outer.stroke.map_or(0.0, |stroke| stroke.width / 2.0),
                )?;
                if let Some((scene, origin)) = viewport.scene_origin() {
                    return scene.push(
                        ctx,
                        Some(node_id),
                        compact::SceneRole::Node,
                        origin + offset,
                        vec![compact::circle(7.0, outer), compact::circle(2.5, inner)],
                        None,
                    );
                }
            }
            #[cfg(feature = "rough-svg")]
            let (outer_d, inner_d) = {
                let rough_start = timing.start();
                let outer_key = StateRoughCacheKey {
                    // Shoal start and end share the same closed outer contour.
                    tag: if ctx.uses_shoal_hand_drawn() { 7 } else { 1 },
                    a: 14.0f64.to_bits(),
                    b: 0,
                    c: 0,
                    seed: rough.randomness.seed(),
                };
                let inner_key = StateRoughCacheKey {
                    tag: 2,
                    a: 5.0f64.to_bits(),
                    b: 0,
                    c: 0,
                    seed: rough.randomness.seed(),
                };
                if timing.is_enabled() {
                    details.leaf_roughjs_calls += 2;
                    details.leaf_roughjs_unique.extend([outer_key, inner_key]);
                }

                let outer_d = ctx.rough_cache.get_or_build_circle(outer_key, || {
                    rough
                        .rough_start_circle_path(14.0)
                        .unwrap_or_else(|| "M0,0".to_string())
                });
                let inner_d = ctx.rough_cache.get_or_build_circle(inner_key, || {
                    rough
                        .rough_start_circle_path(5.0)
                        .unwrap_or_else(|| "M0,0".to_string())
                });
                if let Some(s) = rough_start {
                    details.leaf_nodes_roughjs += s.elapsed();
                }
                (outer_d, inner_d)
            };
            #[cfg(not(feature = "rough-svg"))]
            let (outer_d, inner_d) = (plain_circle(7.0), plain_circle(2.5));
            // RoughJS emits the same base paints for every look. Neo's stylesheet supplies
            // its final stroke; copying that CSS into inline style would change the cascade.
            let outer_surface = crate::state::StateTerminalSurface::SpecialEndOuterClassic;
            let inner_surface = crate::state::StateTerminalSurface::SpecialEndInnerClassic;
            let compatibility_outer_fill = compatibility.terminal_paint_css(
                outer_surface,
                crate::state::StateTerminalPaintProperty::Fill,
                ctx.diagram_id,
            );
            let compatibility_outer_stroke = compatibility.terminal_paint_css(
                outer_surface,
                crate::state::StateTerminalPaintProperty::Stroke,
                ctx.diagram_id,
            );
            let inner_fill = compatibility.terminal_paint_css(
                inner_surface,
                crate::state::StateTerminalPaintProperty::Fill,
                ctx.diagram_id,
            );
            let inner_stroke = compatibility.terminal_paint_css(
                inner_surface,
                crate::state::StateTerminalPaintProperty::Stroke,
                ctx.diagram_id,
            );
            let outer_fill = fill_override.unwrap_or(compatibility_outer_fill.as_ref());
            let outer_stroke_width = stroke_width_override
                .unwrap_or_else(|| compatibility.terminal_stroke_width_value(outer_surface))
                .max(0.0);
            let inner_stroke_width = compatibility
                .terminal_stroke_width_value(inner_surface)
                .max(0.0);
            let outer_width = neo_path_width.unwrap_or(outer_stroke_width);
            viewport.include_path(&outer_d, offset, outer_width)?;
            viewport.include_path(
                &inner_d,
                offset,
                neo_path_width.unwrap_or(inner_stroke_width),
            )?;
            let fill_path_style_escaped = escape_attr(fill_path_style_attr);
            let stroke_path_style_escaped = escape_attr(stroke_path_style_attr);
            let inner_fill_path_style_escaped = escape_attr(
                node_style
                    .map(crate::state::StateNodeStylePlan::special_state_inner_fill_path_style_attr)
                    .unwrap_or_default(),
            );
            let inner_stroke_path_style_escaped = escape_attr(
                node_style
                    .map(
                        crate::state::StateNodeStylePlan::special_state_inner_stroke_path_style_attr,
                    )
                    .unwrap_or_default(),
            );
            let _g_emit = detail_guard(timing, &mut details.leaf_nodes_emit);
            let _ = write!(
                out,
                r##"<g class="node default" id="{}" data-look="{}" transform="translate({}, {})"{}><g class="outer-path"{}><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path{closed_rough_outline} d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/><g><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path{closed_rough_outline} d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/></g></g></g>"##,
                node_dom_id,
                escape_attr(data_look),
                fmt(cx),
                fmt(cy),
                node_attrs,
                small_shadow_attr,
                outer_d.as_str(),
                escape_attr(outer_fill),
                fill_path_style_escaped,
                outer_d.as_str(),
                // Mermaid's stateEnd outer path keeps the compatibility stroke as its
                // presentation attribute. A classDef override is emitted in `style`, where it
                // can override that fallback without changing the terminal's base SVG shape.
                escape_attr(&compatibility_outer_stroke),
                fmt(outer_stroke_width),
                stroke_path_style_escaped,
                inner_d.as_str(),
                escape_attr(&inner_fill),
                inner_fill_path_style_escaped,
                inner_d.as_str(),
                escape_attr(&inner_stroke),
                fmt(inner_stroke_width),
                inner_stroke_path_style_escaped,
            );
            drop(_g_emit);
        }
        "fork" | "join" => {
            #[cfg(feature = "native-compact")]
            if viewport.scene.is_some() {
                use super::compact;
                use crate::state::{StateNodeKind, StateTerminalSurface};
                let surface = compatibility
                    .node_shape_surface(node, StateNodeKind::Special)
                    .unwrap_or(StateTerminalSurface::SpecialForkJoinClassic);
                let paint = compact::surface_paint(ctx, surface, node_style)?;
                let bounds = state_svg_rect(-w / 2.0, -h / 2.0, w, h);
                viewport.include_rect(
                    bounds + offset,
                    paint.stroke.map_or(0.0, |stroke| stroke.width / 2.0),
                )?;
                if let Some((scene, origin)) = viewport.scene_origin() {
                    return scene.push(
                        ctx,
                        Some(node_id),
                        compact::SceneRole::Node,
                        origin + offset,
                        vec![compact::rect(bounds, radius_override.unwrap_or(0.0), paint)],
                        None,
                    );
                }
            }
            #[cfg(feature = "rough-svg")]
            let (fill_d, stroke_d) = {
                let rough_start = timing.start();
                let key = StateRoughCacheKey {
                    tag: 3,
                    a: w.to_bits(),
                    b: h.to_bits(),
                    c: 0,
                    seed: rough.randomness.seed(),
                };
                if timing.is_enabled() {
                    details.leaf_roughjs_calls += 1;
                    details.leaf_roughjs_unique.insert(key);
                }
                let (fill_d, stroke_d) = ctx.rough_cache.get_or_build_paths(key, || {
                    rough
                        .rough_fork_join_paths(w, h)
                        .unwrap_or_else(|| ("M0,0".to_string(), "M0,0".to_string()))
                });
                if let Some(s) = rough_start {
                    details.leaf_nodes_roughjs += s.elapsed();
                }
                (fill_d, stroke_d)
            };
            #[cfg(not(feature = "rough-svg"))]
            let (fill_d, stroke_d) = {
                let path = crate::rect_path(-w / 2.0, -h / 2.0, w, h);
                (path.clone(), path)
            };
            let surface = crate::state::StateTerminalSurface::SpecialForkJoinClassic;
            let compatibility_fill = compatibility.terminal_paint_css(
                surface,
                crate::state::StateTerminalPaintProperty::Fill,
                ctx.diagram_id,
            );
            let compatibility_stroke = compatibility.terminal_paint_css(
                surface,
                crate::state::StateTerminalPaintProperty::Stroke,
                ctx.diagram_id,
            );
            let fill_attr = fill_override.unwrap_or(compatibility_fill.as_ref());
            let stroke_attr = stroke_override.unwrap_or(compatibility_stroke.as_ref());
            let stroke_width_attr = stroke_width_override
                .unwrap_or_else(|| compatibility.terminal_stroke_width_value(surface))
                .max(0.0);
            viewport.include_rough_pair(
                &fill_d,
                &stroke_d,
                offset,
                rough_widths(stroke_width_attr),
            )?;
            let fill_path_style_escaped = escape_attr(fill_path_style_attr);
            let stroke_path_style_escaped = escape_attr(stroke_path_style_attr);
            let _g_emit = detail_guard(timing, &mut details.leaf_nodes_emit);
            let _ = write!(
                out,
                r##"<g class="{}" id="{}" data-look="{}" transform="translate({}, {})"{}><g><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path{closed_rough_outline} d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/></g></g>"##,
                escape_attr_display(&node_class),
                node_dom_id,
                escape_attr_display(data_look),
                fmt_display(cx),
                fmt_display(cy),
                node_attrs,
                fill_d.as_str(),
                escape_attr_display(fill_attr),
                fill_path_style_escaped,
                stroke_d.as_str(),
                escape_attr_display(stroke_attr),
                fmt_display(stroke_width_attr),
                stroke_path_style_escaped
            );
            drop(_g_emit);
        }
        "choice" => {
            #[cfg(feature = "native-compact")]
            if viewport.scene.is_some() {
                use super::compact;
                use crate::state::{StateNodeKind, StateTerminalSurface};
                use merman_render_core::paint_scene::ScenePathCommand;
                let surface = compatibility
                    .node_shape_surface(node, StateNodeKind::Special)
                    .unwrap_or(StateTerminalSurface::SpecialChoiceClassic);
                let paint = compact::surface_paint(ctx, surface, node_style)?;
                let bounds = state_svg_rect(-w / 2.0, -h / 2.0, w, h);
                viewport.include_rect(
                    bounds + offset,
                    paint.stroke.map_or(0.0, |stroke| stroke.width),
                )?;
                let [bottom, right, top, left] = state_choice_points(w, h).map(|(x, y)| [x, y]);
                let commands = vec![
                    ScenePathCommand::MoveTo(bottom),
                    ScenePathCommand::LineTo(right),
                    ScenePathCommand::LineTo(top),
                    ScenePathCommand::LineTo(left),
                    ScenePathCommand::Close,
                ];
                if let Some((scene, origin)) = viewport.scene_origin() {
                    return scene.push(
                        ctx,
                        Some(node_id),
                        compact::SceneRole::Node,
                        origin + offset,
                        vec![compact::path(commands, paint, None, None)],
                        None,
                    );
                }
            }
            #[cfg(feature = "rough-svg")]
            let (fill_d, stroke_d) = {
                let rough_start = timing.start();
                let key = StateRoughCacheKey {
                    tag: 4,
                    a: w.to_bits(),
                    b: h.to_bits(),
                    c: 0,
                    seed: rough.randomness.seed(),
                };
                if timing.is_enabled() {
                    details.leaf_roughjs_calls += 1;
                    details.leaf_roughjs_unique.insert(key);
                }
                let (fill_d, stroke_d) = ctx.rough_cache.get_or_build_paths(key, || {
                    rough
                        .rough_choice_paths(w, h)
                        .unwrap_or_else(|| ("M0,0".to_string(), "M0,0".to_string()))
                });
                if let Some(s) = rough_start {
                    details.leaf_nodes_roughjs += s.elapsed();
                }
                (fill_d, stroke_d)
            };
            #[cfg(not(feature = "rough-svg"))]
            let (fill_d, stroke_d) = {
                let path = {
                    let [(x0, y0), (x1, y1), (x2, y2), (x3, y3)] = state_choice_points(w, h);
                    format!("M{x0} {y0}L{x1} {y1}L{x2} {y2}L{x3} {y3}Z")
                };
                (path.clone(), path)
            };

            let surface = crate::state::StateTerminalSurface::SpecialChoiceClassic;
            let compatibility_fill = compatibility.terminal_paint_css(
                surface,
                crate::state::StateTerminalPaintProperty::Fill,
                ctx.diagram_id,
            );
            let compatibility_stroke = compatibility.terminal_paint_css(
                surface,
                crate::state::StateTerminalPaintProperty::Stroke,
                ctx.diagram_id,
            );
            let fill_attr = fill_override.unwrap_or(compatibility_fill.as_ref());
            let stroke_attr = stroke_override.unwrap_or(compatibility_stroke.as_ref());
            let stroke_width_attr = stroke_width_override
                .unwrap_or_else(|| compatibility.terminal_stroke_width_value(surface))
                .max(0.0);
            viewport.include_rough_pair(
                &fill_d,
                &stroke_d,
                offset,
                rough_widths(stroke_width_attr),
            )?;
            let fill_path_style_escaped = escape_attr(fill_path_style_attr);
            let stroke_path_style_escaped = escape_attr(stroke_path_style_attr);
            let _g_emit = detail_guard(timing, &mut details.leaf_nodes_emit);
            let _ = write!(
                out,
                r##"<g class="{}" id="{}" data-look="{}" transform="translate({}, {})"{}><g><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path{closed_rough_outline} d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/></g></g>"##,
                escape_attr_display(&node_class),
                node_dom_id,
                escape_attr_display(data_look),
                fmt_display(cx),
                fmt_display(cy),
                node_attrs,
                fill_d.as_str(),
                escape_attr_display(fill_attr),
                fill_path_style_escaped,
                stroke_d.as_str(),
                escape_attr_display(stroke_attr),
                fmt_display(stroke_width_attr),
                stroke_path_style_escaped
            );
            drop(_g_emit);
        }
        "note" => {
            let label = state_node_label_text(node);
            let label_owner = crate::state::StateLabelOwner::Node(node_id);
            let measured_label = ctx.label_sidecar.measured_native_geometry(label_owner);
            let measure_start = timing.start();
            let wrap_mode = if ctx.html_labels {
                WrapMode::HtmlLike
            } else {
                WrapMode::SvgLike
            };
            let measurement = measured_label.map_or_else(
                || {
                    crate::state::measure_state_markdown_label(
                        &label,
                        ctx.measurer,
                        node_text_style,
                        Some(ctx.html_label_wrapping_width),
                        wrap_mode,
                    )
                },
                |geometry| crate::state::StateLabelMeasurement {
                    metrics: geometry.layout_metrics(),
                    uses_html_wrapping_table: false,
                },
            );
            let metrics = &measurement.metrics;
            if let Some(s) = measure_start {
                details.leaf_nodes_measure += s.elapsed();
            }
            let lw = state_leaf_label_width(node, &label, metrics.width, ctx.label_min_width);
            let lh = metrics.height.max(0.0);
            let note_radius = normalized_rounded_rect_radius(w, h, radius_override.unwrap_or(0.0));
            let surface = crate::state::StateTerminalSurface::NoteClassic;
            viewport.include_rect(state_svg_rect(-lw / 2.0, -lh / 2.0, lw, lh) + offset, 0.0)?;
            #[cfg(feature = "native-compact")]
            if viewport.scene.is_some() {
                use super::compact;
                let surface = compatibility
                    .node_shape_surface(node, crate::state::StateNodeKind::Note)
                    .unwrap_or(surface);
                let paint = compact::surface_paint(ctx, surface, node_style)?;
                let bounds = state_svg_rect(-w / 2.0, -h / 2.0, w, h);
                viewport.include_rect(
                    bounds + offset,
                    paint.stroke.map_or(0.0, |stroke| stroke.width / 2.0),
                )?;
                let mut items = vec![compact::rect(bounds, note_radius, paint)];
                compact::Label {
                    text: &label,
                    measured: measured_label,
                    position: [-lw / 2.0, -lh / 2.0],
                    centered: false,
                    style: node_text_style,
                    ink: compact::label_ink(
                        node_style,
                        adaptive_ink.unwrap_or(&compatibility.note_text),
                    ),
                }
                .append(&mut items, ctx)?;
                if let Some((scene, origin)) = viewport.scene_origin() {
                    return scene.push(
                        ctx,
                        Some(node_id),
                        compact::SceneRole::Note,
                        origin + offset,
                        items,
                        None,
                    );
                }
            }
            #[cfg(feature = "rough-svg")]
            let (fill_d, stroke_d) = {
                let rough_start = timing.start();
                let key = note_rough_cache_key(w, h, note_radius, rough.randomness.seed());
                if timing.is_enabled() {
                    details.leaf_roughjs_calls += 1;
                    details.leaf_roughjs_unique.insert(key);
                }
                let (fill_d, stroke_d) = ctx.rough_cache.get_or_build_paths(key, || {
                    if note_radius == 0.0 {
                        rough.rough_leaf_rect_paths(w, h)
                    } else {
                        rough.rough_rounded_rect_paths(w, h, note_radius)
                    }
                    .unwrap_or_else(|| ("M0,0".to_string(), "M0,0".to_string()))
                });
                if let Some(s) = rough_start {
                    details.leaf_nodes_roughjs += s.elapsed();
                }
                (fill_d, stroke_d)
            };
            #[cfg(not(feature = "rough-svg"))]
            let (fill_d, stroke_d) = {
                let path = {
                    use kurbo::Shape;
                    kurbo::Rect::new(-w / 2.0, -h / 2.0, w / 2.0, h / 2.0)
                        .to_rounded_rect(note_radius)
                        .to_path(0.1)
                        .to_svg()
                };
                (path.clone(), path)
            };
            let compatibility_fill = compatibility.terminal_paint_css(
                surface,
                crate::state::StateTerminalPaintProperty::Fill,
                ctx.diagram_id,
            );
            let compatibility_stroke = compatibility.terminal_paint_css(
                surface,
                crate::state::StateTerminalPaintProperty::Stroke,
                ctx.diagram_id,
            );
            let fill_attr = fill_override.unwrap_or(compatibility_fill.as_ref());
            let stroke_attr = stroke_override.unwrap_or(compatibility_stroke.as_ref());
            let stroke_width_attr = stroke_width_override
                .unwrap_or_else(|| compatibility.terminal_stroke_width_value(surface))
                .max(0.0);
            viewport.include_rough_pair(
                &fill_d,
                &stroke_d,
                offset,
                rough_widths(stroke_width_attr),
            )?;
            let label_html_start = timing.start();
            let label_span_style = (!text_style_attr.is_empty()).then_some(text_style_attr);
            let label_dom = if ctx.html_labels {
                state_node_label_html_with_style(
                    &label,
                    label_span_style,
                    node_text_style.font_size,
                )
            } else {
                state_native_svg_text_label(&label, measured_label, false, label_span_style)
            };
            if let Some(s) = label_html_start {
                details.leaf_nodes_label_html += s.elapsed();
            }
            let fill_path_style_escaped = escape_attr_display(fill_path_style_attr);
            let stroke_path_style_escaped = escape_attr_display(stroke_path_style_attr);
            let label_style_escaped = escape_attr_display(text_style_attr);
            let _g_emit = detail_guard(timing, &mut details.leaf_nodes_emit);
            if ctx.html_labels {
                let div_style = if measurement.uses_html_wrapping_table {
                    format!(
                        "{}display: table; white-space: break-spaces; line-height: 1.5; max-width: {}px; text-align: center; width: {}px;",
                        div_style_prefix,
                        fmt(ctx.html_label_wrapping_width),
                        fmt(ctx.html_label_wrapping_width),
                    )
                } else if lw > metrics.width {
                    format!(
                        "{}display: table; white-space: nowrap; line-height: 1.5; max-width: {}px; text-align: center; width: {}px;",
                        div_style_prefix,
                        fmt(ctx.html_label_wrapping_width),
                        fmt(lw),
                    )
                } else {
                    format!(
                        "{}display: table-cell; white-space: nowrap; line-height: 1.5; max-width: {}px; text-align: center;",
                        div_style_prefix,
                        fmt(ctx.html_label_wrapping_width),
                    )
                };
                let _ = write!(
                    out,
                    r##"<g class="{}" id="{}" data-look="{}" transform="translate({}, {})"{}><g class="basic label-container outer-path"><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/></g><g class="label noteLabel" style="{}" transform="translate({}, {})"><rect/><foreignObject width="{}" height="{}"{}><div xmlns="http://www.w3.org/1999/xhtml" style="{}">{}</div></foreignObject></g></g>"##,
                    escape_attr_display(&node_class),
                    node_dom_id,
                    escape_attr_display(data_look),
                    fmt_display(cx),
                    fmt_display(cy),
                    node_attrs,
                    fill_d.as_str(),
                    escape_attr_display(fill_attr),
                    fill_path_style_escaped,
                    stroke_d.as_str(),
                    escape_attr_display(stroke_attr),
                    fmt_display(stroke_width_attr),
                    stroke_path_style_escaped,
                    label_style_escaped,
                    fmt_display(-lw / 2.0),
                    fmt_display(-lh / 2.0),
                    fmt_display(lw),
                    fmt_display(lh),
                    overflow(lw, lh),
                    escape_attr(&div_style),
                    label_dom
                );
            } else {
                let _ = write!(
                    out,
                    r##"<g class="{}" id="{}" data-look="{}" transform="translate({}, {})"{}><g class="basic label-container outer-path"><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/></g><g class="label noteLabel" style="{}" transform="translate({}, {})"><rect/>{}</g></g>"##,
                    escape_attr_display(&node_class),
                    node_dom_id,
                    escape_attr_display(data_look),
                    fmt_display(cx),
                    fmt_display(cy),
                    node_attrs,
                    fill_d.as_str(),
                    escape_attr_display(fill_attr),
                    fill_path_style_escaped,
                    stroke_d.as_str(),
                    escape_attr_display(stroke_attr),
                    fmt_display(stroke_width_attr),
                    stroke_path_style_escaped,
                    label_style_escaped,
                    fmt_display(-lw / 2.0),
                    fmt_display(-lh / 2.0),
                    label_dom
                );
            }
            drop(_g_emit);
        }
        "rectWithTitle" => {
            let title = node
                .label
                .as_ref()
                .map(state_value_to_label_text)
                .unwrap_or_else(|| node.id.clone());
            let desc = node
                .description
                .as_ref()
                .map(|v| v.join("\n"))
                .unwrap_or_default();
            let measured_title = ctx
                .label_sidecar
                .measured_native_geometry(crate::state::StateLabelOwner::NodeTitle(node_id));
            let measured_description = ctx
                .label_sidecar
                .measured_native_geometry(crate::state::StateLabelOwner::NodeDescription(node_id));
            let measure_start = timing.start();
            let wrap_mode = if ctx.html_labels {
                WrapMode::HtmlLike
            } else {
                WrapMode::SvgLikeSingleRun
            };
            let title_metrics = measured_title.map_or_else(
                || {
                    if ctx.html_labels {
                        ctx.measurer
                            .measure_wrapped(&title, node_text_style, None, wrap_mode)
                    } else {
                        crate::state::StateLabelMeasurement::plain_svg_metrics(
                            &title,
                            ctx.measurer,
                            node_text_style,
                        )
                    }
                },
                crate::state::StateNativeLabelGeometry::layout_metrics,
            );
            let desc_metrics = measured_description.map_or_else(
                || {
                    if ctx.html_labels {
                        ctx.measurer
                            .measure_wrapped(&desc, node_text_style, None, wrap_mode)
                    } else {
                        crate::state::StateLabelMeasurement::plain_svg_metrics(
                            &desc,
                            ctx.measurer,
                            node_text_style,
                        )
                    }
                },
                crate::state::StateNativeLabelGeometry::layout_metrics,
            );
            if let Some(s) = measure_start {
                details.leaf_nodes_measure += s.elapsed();
            }

            let title_w = title_metrics.width.max(0.0);
            let title_h = title_metrics.height.max(0.0);
            let desc_w = desc_metrics.width.max(0.0);
            let desc_h = desc_metrics.height.max(0.0);
            let padding = padding_override
                .or(node.padding)
                .unwrap_or(ctx.state_padding)
                .max(0.0);
            let geometry = crate::state::RectWithTitleGeometry::from_metrics(
                title_w, title_h, desc_w, desc_h, padding,
            );
            if viewport.is_painted() {
                let surface = compatibility
                    .node_shape_surface(node, crate::state::StateNodeKind::Ordinary)
                    .expect("titled State node must have a compatibility surface");
                let stroke_width = stroke_width_override
                    .unwrap_or_else(|| compatibility.terminal_stroke_width_value(surface));
                let outset = stroke_width / 2.0;
                viewport.include_rect(state_svg_rect(-w / 2.0, -h / 2.0, w, h) + offset, outset)?;
                viewport.include_rect(
                    state_svg_rect(-w / 2.0, geometry.divider_y, w, 0.0) + offset,
                    outset,
                )?;
                let label_offset = offset + state_svg_offset(geometry.label_x, geometry.label_y);
                viewport.include_rect(
                    state_svg_rect(0.0, 0.0, title_w, title_h)
                        + label_offset
                        + state_svg_offset(geometry.title_x, 0.0),
                    0.0,
                )?;
                viewport.include_rect(
                    state_svg_rect(0.0, 0.0, desc_w, desc_h)
                        + label_offset
                        + state_svg_offset(geometry.description_x, geometry.description_y),
                    0.0,
                )?;
            }
            #[cfg(feature = "native-compact")]
            if let Some((scene, origin)) = viewport.scene_origin() {
                use super::compact;
                use merman_render_core::paint_scene::{ScenePaint, ScenePathCommand};
                let Some(surface) =
                    compatibility.node_shape_surface(node, crate::state::StateNodeKind::Ordinary)
                else {
                    return Err(compact::unsupported("state-titled-node"));
                };
                let paint = compact::surface_paint(ctx, surface, node_style)?;
                let bounds = state_svg_rect(-w / 2.0, -h / 2.0, w, h);
                let mut items = vec![compact::rect(bounds, radius_override.unwrap_or(5.0), paint)];
                let divider = compact::paint("none", &compatibility.state_border, 1.0, node_style)?;
                items.push(compact::path(
                    vec![
                        ScenePathCommand::MoveTo([-w / 2.0, geometry.divider_y]),
                        ScenePathCommand::LineTo([w / 2.0, geometry.divider_y]),
                    ],
                    ScenePaint {
                        fill: None,
                        stroke: divider.stroke,
                    },
                    None,
                    None,
                ));
                let ink = compact::label_ink(node_style, adaptive_ink.unwrap_or(default_ink));
                for (text, measured, [x, y]) in [
                    (title.as_str(), measured_title, [geometry.title_x, 0.0]),
                    (
                        desc.as_str(),
                        measured_description,
                        [geometry.description_x, geometry.description_y],
                    ),
                ] {
                    compact::Label {
                        text,
                        measured,
                        position: [geometry.label_x + x, geometry.label_y + y],
                        centered: false,
                        style: node_text_style,
                        ink,
                    }
                    .append(&mut items, ctx)?;
                }
                return scene.push(
                    ctx,
                    Some(node_id),
                    compact::SceneRole::Node,
                    origin + offset,
                    items,
                    None,
                );
            }
            let label_html_start = timing.start();
            let label_span_style = (!text_style_attr.is_empty()).then_some(text_style_attr);
            let (title_dom, desc_dom) = if ctx.html_labels {
                let html_style = label_span_style.filter(|_| ctx.uses_native_paint());
                (
                    crate::state::label_svg::state_node_label_plain_html_with_style(
                        &title, html_style,
                    ),
                    crate::state::label_svg::state_node_label_plain_html_with_style(
                        &desc, html_style,
                    ),
                )
            } else {
                (
                    state_native_svg_text_label(&title, measured_title, false, label_span_style),
                    state_native_svg_text_label(
                        &desc,
                        measured_description,
                        false,
                        label_span_style,
                    ),
                )
            };
            if let Some(s) = label_html_start {
                details.leaf_nodes_label_html += s.elapsed();
            }
            let rect_style = state_rect_style(shape_style_attr, radius_override);
            let shape_style_escaped = escape_attr_display(&rect_style);
            let divider_style_escaped = escape_attr_display(shape_style_attr);
            let label_style_escaped = escape_attr_display(text_style_attr);
            let html_div_style_raw = format!(
                "{}display: table-cell; white-space: nowrap; line-height: 1.5;",
                div_style_prefix
            );
            let html_div_style = escape_attr_display(&html_div_style_raw);
            let radius_attrs = radius_override
                .map(|radius| {
                    format!(
                        r#" rx="{}" ry="{}""#,
                        fmt_display(radius.max(0.0)),
                        fmt_display(radius.max(0.0))
                    )
                })
                .unwrap_or_default();
            let _g_emit = detail_guard(timing, &mut details.leaf_nodes_emit);
            if ctx.html_labels {
                let _ = write!(
                    out,
                    r#"<g class="{}" id="{}" data-look="{}" transform="translate({}, {})"{}><g><rect class="outer title-state" style="{}"{} x="{}" y="{}" width="{}" height="{}"/><line class="divider" style="{}" x1="{}" x2="{}" y1="{}" y2="{}"/></g><g class="label" style="{}" transform="translate({}, {})"><foreignObject width="{}" height="{}" transform="translate( {}, 0)"{}><div xmlns="http://www.w3.org/1999/xhtml" style="{}">{}</div></foreignObject><foreignObject width="{}" height="{}" transform="translate( {}, {})"{}><div xmlns="http://www.w3.org/1999/xhtml" style="{}">{}</div></foreignObject></g></g>"#,
                    escape_attr_display(&node_class),
                    node_dom_id,
                    escape_attr_display(data_look),
                    fmt_display(cx),
                    fmt_display(cy),
                    node_attrs,
                    shape_style_escaped,
                    radius_attrs,
                    fmt_display(-w / 2.0),
                    fmt_display(-h / 2.0),
                    fmt_display(w),
                    fmt_display(h),
                    divider_style_escaped,
                    fmt_display(-w / 2.0),
                    fmt_display(w / 2.0),
                    fmt_display(geometry.divider_y),
                    fmt_display(geometry.divider_y),
                    label_style_escaped,
                    fmt_display(geometry.label_x),
                    fmt_display(geometry.label_y),
                    fmt_display(title_w),
                    fmt_display(title_h),
                    fmt_display(geometry.title_x),
                    overflow(title_w, title_h),
                    html_div_style,
                    title_dom,
                    fmt_display(desc_w),
                    fmt_display(desc_h),
                    fmt_display(geometry.description_x),
                    fmt_display(geometry.description_y),
                    overflow(desc_w, desc_h),
                    html_div_style,
                    desc_dom
                );
            } else {
                let _ = write!(
                    out,
                    r#"<g class="{}" id="{}" data-look="{}" transform="translate({}, {})"{}><g><rect class="outer title-state" style="{}"{} x="{}" y="{}" width="{}" height="{}"/><line class="divider" style="{}" x1="{}" x2="{}" y1="{}" y2="{}"/></g><g class="label" style="{}" transform="translate({}, {})"><g transform="translate({}, 0)">{}</g><g transform="translate({}, {})">{}</g></g></g>"#,
                    escape_attr_display(&node_class),
                    node_dom_id,
                    escape_attr_display(data_look),
                    fmt_display(cx),
                    fmt_display(cy),
                    node_attrs,
                    shape_style_escaped,
                    radius_attrs,
                    fmt_display(-w / 2.0),
                    fmt_display(-h / 2.0),
                    fmt_display(w),
                    fmt_display(h),
                    divider_style_escaped,
                    fmt_display(-w / 2.0),
                    fmt_display(w / 2.0),
                    fmt_display(geometry.divider_y),
                    fmt_display(geometry.divider_y),
                    label_style_escaped,
                    fmt_display(geometry.label_x),
                    fmt_display(geometry.label_y),
                    fmt_display(geometry.title_x),
                    title_dom,
                    fmt_display(geometry.description_x),
                    fmt_display(geometry.description_y),
                    desc_dom
                );
            }
            drop(_g_emit);
        }
        _ => {
            let label = state_node_label_text(node);
            let label_owner = crate::state::StateLabelOwner::Node(node_id);
            let measured_label = ctx.label_sidecar.measured_native_geometry(label_owner);

            let measure_start = timing.start();
            let wrap_mode = if ctx.html_labels {
                WrapMode::HtmlLike
            } else {
                WrapMode::SvgLike
            };
            let measurement = measured_label.map_or_else(
                || {
                    crate::state::measure_state_markdown_label(
                        &label,
                        ctx.measurer,
                        node_text_style,
                        Some(ctx.html_label_wrapping_width),
                        wrap_mode,
                    )
                },
                |geometry| crate::state::StateLabelMeasurement {
                    metrics: geometry.layout_metrics(),
                    uses_html_wrapping_table: false,
                },
            );
            let metrics = &measurement.metrics;
            if let Some(s) = measure_start {
                details.leaf_nodes_measure += s.elapsed();
            }

            let lw = state_leaf_label_width(node, &label, metrics.width, ctx.label_min_width);
            let lh = metrics.height.max(0.0);

            let surface = compatibility
                .node_shape_surface(node, crate::state::StateNodeKind::Ordinary)
                .expect("ordinary State node must have a compatibility surface");
            #[cfg(any(feature = "rough-svg", feature = "native-compact"))]
            let compatibility_fill = compatibility.terminal_paint_css(
                surface,
                crate::state::StateTerminalPaintProperty::Fill,
                ctx.diagram_id,
            );
            #[cfg(any(feature = "rough-svg", feature = "native-compact"))]
            let compatibility_stroke = compatibility.terminal_paint_css(
                surface,
                crate::state::StateTerminalPaintProperty::Stroke,
                ctx.diagram_id,
            );
            #[cfg(any(feature = "rough-svg", feature = "native-compact"))]
            let fill_attr = fill_override.unwrap_or(compatibility_fill.as_ref());
            #[cfg(any(feature = "rough-svg", feature = "native-compact"))]
            let stroke_attr = stroke_override.unwrap_or(compatibility_stroke.as_ref());
            let stroke_width_attr = stroke_width_override
                .unwrap_or_else(|| compatibility.terminal_stroke_width_value(surface))
                .max(0.0);

            let label_span_style = if text_style_attr.is_empty() {
                None
            } else {
                Some(text_style_attr)
            };
            let center_svg_text = !ctx.html_labels && ctx.uses_canonical_routes();
            let label_x = if center_svg_text { 0.0 } else { -lw / 2.0 };
            viewport.include_rect(state_svg_rect(-lw / 2.0, -lh / 2.0, lw, lh) + offset, 0.0)?;
            #[cfg(feature = "native-compact")]
            if viewport.scene.is_some() {
                use super::compact;
                let body = StateRectBody::new(ln, node_style, compatibility);
                let bounds = state_svg_rect(
                    -body.width / 2.0,
                    -body.height / 2.0,
                    body.width,
                    body.height,
                );
                viewport.include_rect(bounds + offset, stroke_width_attr / 2.0)?;
                let Some((scene, origin)) = viewport.scene_origin() else {
                    return Ok(());
                };
                let paint = compact::paint(fill_attr, stroke_attr, stroke_width_attr, node_style)?;
                let mut items = vec![compact::rect(bounds, body.radius, paint)];
                compact::Label {
                    text: &label,
                    measured: measured_label,
                    position: [label_x, -lh / 2.0],
                    centered: center_svg_text,
                    style: node_text_style,
                    ink: compact::label_ink(node_style, adaptive_ink.unwrap_or(default_ink)),
                }
                .append(&mut items, ctx)?;
                return scene.push(
                    ctx,
                    Some(node_id),
                    compact::SceneRole::Node,
                    origin + offset,
                    items,
                    None,
                );
            }
            let label_html_start = timing.start();
            let label_dom = if ctx.html_labels {
                state_node_label_html_with_style(
                    &label,
                    label_span_style,
                    node_text_style.font_size,
                )
            } else {
                state_native_svg_text_label(
                    &label,
                    measured_label,
                    center_svg_text,
                    label_span_style,
                )
            };
            if let Some(s) = label_html_start {
                details.leaf_nodes_label_html += s.elapsed();
            }

            let div_style = if measurement.uses_html_wrapping_table {
                format!(
                    r#"{}display: table; white-space: break-spaces; line-height: 1.5; max-width: {}px; text-align: center; width: {}px;"#,
                    div_style_prefix,
                    fmt(ctx.html_label_wrapping_width),
                    fmt(ctx.html_label_wrapping_width),
                )
            } else if lw > metrics.width {
                format!(
                    r#"{}display: table; white-space: nowrap; line-height: 1.5; max-width: {}px; text-align: center; width: {}px;"#,
                    div_style_prefix,
                    fmt(ctx.html_label_wrapping_width),
                    fmt(lw),
                )
            } else {
                format!(
                    r#"{}display: table-cell; white-space: nowrap; line-height: 1.5; max-width: {}px; text-align: center;"#,
                    div_style_prefix,
                    fmt(ctx.html_label_wrapping_width)
                )
            };

            if effective_look != "handDrawn" {
                let body = StateRectBody::new(ln, node_style, compatibility);
                viewport.include_rect(
                    state_svg_rect(
                        -body.width / 2.0,
                        -body.height / 2.0,
                        body.width,
                        body.height,
                    ) + offset,
                    stroke_width_attr / 2.0,
                )?;
                let _g_emit = detail_guard(timing, &mut details.leaf_nodes_emit);
                let _ = write!(
                    out,
                    r#"<g class="{}" id="{}" data-look="{}" transform="translate({}, {})"{}>"#,
                    escape_attr_display(&node_class),
                    node_dom_id,
                    escape_attr_display(data_look),
                    fmt_display(cx),
                    fmt_display(cy),
                    node_attrs,
                );
                body.write(out, None);
                if ctx.html_labels {
                    let _ = write!(
                        out,
                        r##"<g class="label" style="{}" transform="translate({}, {})"><rect/><foreignObject width="{}" height="{}"{}><div xmlns="http://www.w3.org/1999/xhtml" style="{}">{}</div></foreignObject></g></g>"##,
                        escape_attr_display(text_style_attr),
                        fmt_display(-lw / 2.0),
                        fmt_display(-lh / 2.0),
                        fmt_display(lw),
                        fmt_display(lh),
                        overflow(lw, lh),
                        escape_attr(&div_style),
                        label_dom,
                    );
                } else {
                    let _ = write!(
                        out,
                        r##"<g class="label" style="{}" transform="translate({}, {})"><rect/>{}</g></g>"##,
                        escape_attr_display(text_style_attr),
                        fmt_display(label_x),
                        fmt_display(-lh / 2.0),
                        label_dom,
                    );
                }
                drop(_g_emit);
                out.push_str(&link_close);
                return Ok(());
            }

            #[cfg(feature = "rough-svg")]
            {
                let rough_start = timing.start();
                let rect_radius = super::roughjs::normalized_rounded_rect_radius(
                    w,
                    h,
                    radius_override.unwrap_or(5.0),
                );
                let key = rounded_rect_rough_cache_key(w, h, rect_radius, rough.randomness.seed());
                if timing.is_enabled() {
                    details.leaf_roughjs_calls += 1;
                    details.leaf_roughjs_unique.insert(key);
                }
                let (fill_d, stroke_d) = ctx.rough_cache.get_or_build_paths(key, || {
                    rough
                        .rough_rounded_rect_paths(w, h, rect_radius)
                        .unwrap_or_else(|| ("M0,0".to_string(), "M0,0".to_string()))
                });
                if let Some(s) = rough_start {
                    details.leaf_nodes_roughjs += s.elapsed();
                }
                viewport.include_rough_pair(
                    &fill_d,
                    &stroke_d,
                    offset,
                    rough_widths(stroke_width_attr),
                )?;

                let _g_emit = detail_guard(timing, &mut details.leaf_nodes_emit);
                if ctx.html_labels {
                    let _ = write!(
                        out,
                        r##"<g class="{}" id="{}" data-look="{}" transform="translate({}, {})"{}><g class="basic label-container outer-path"><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/></g><g class="label" style="{}" transform="translate({}, {})"><rect/><foreignObject width="{}" height="{}"{}><div xmlns="http://www.w3.org/1999/xhtml" style="{}">{}</div></foreignObject></g></g>"##,
                        escape_attr_display(&node_class),
                        node_dom_id,
                        escape_attr_display(data_look),
                        fmt_display(cx),
                        fmt_display(cy),
                        node_attrs,
                        fill_d.as_str(),
                        escape_attr_display(fill_attr),
                        escape_attr_display(fill_path_style_attr),
                        stroke_d.as_str(),
                        escape_attr_display(stroke_attr),
                        fmt_display(stroke_width_attr),
                        escape_attr_display(stroke_path_style_attr),
                        escape_attr_display(text_style_attr),
                        fmt_display(-lw / 2.0),
                        fmt_display(-lh / 2.0),
                        fmt_display(lw),
                        fmt_display(lh),
                        overflow(lw, lh),
                        escape_attr(&div_style),
                        label_dom,
                    );
                } else {
                    let _ = write!(
                        out,
                        r##"<g class="{}" id="{}" data-look="{}" transform="translate({}, {})"{}><g class="basic label-container outer-path"><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/></g><g class="label" style="{}" transform="translate({}, {})"><rect/>{}</g></g>"##,
                        escape_attr_display(&node_class),
                        node_dom_id,
                        escape_attr_display(data_look),
                        fmt_display(cx),
                        fmt_display(cy),
                        node_attrs,
                        fill_d.as_str(),
                        escape_attr_display(fill_attr),
                        escape_attr_display(fill_path_style_attr),
                        stroke_d.as_str(),
                        escape_attr_display(stroke_attr),
                        fmt_display(stroke_width_attr),
                        escape_attr_display(stroke_path_style_attr),
                        escape_attr_display(text_style_attr),
                        fmt_display(label_x),
                        fmt_display(-lh / 2.0),
                        label_dom,
                    );
                }
                drop(_g_emit);
            }
        }
    }
    out.push_str(&link_close);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_radius_style_preserves_prior_declarations_and_default_bytes() {
        assert_eq!(
            state_rect_style("fill:red !important", None),
            "fill:red !important"
        );
        for style in ["fill:red !important", "fill:red !important;"] {
            assert_eq!(
                state_rect_style(style, Some(12.0)),
                "fill:red !important;rx:12px;ry:12px;"
            );
        }
    }

    #[cfg(feature = "rough-svg")]
    #[test]
    fn note_cache_key_tracks_normalized_radius_without_colliding_with_rects() {
        let seed = roughr::core::RoughJsSeed::new(1.0);
        let square = note_rough_cache_key(100.0, 40.0, 0.0, seed);
        let rounded = note_rough_cache_key(100.0, 40.0, 12.0, seed);
        let clamped = note_rough_cache_key(100.0, 40.0, 100.0, seed);
        let max = note_rough_cache_key(100.0, 40.0, 20.0, seed);
        let ordinary_rect = rounded_rect_rough_cache_key(100.0, 40.0, 12.0, seed);

        assert_eq!(square.tag, 5);
        assert_eq!(ordinary_rect.tag, 6);
        assert_ne!(square, rounded);
        assert_ne!(rounded, ordinary_rect);
        assert_eq!(clamped, max);
        assert_eq!(square.c, 0.0f64.to_bits());
        assert_eq!(rounded.c, 12.0f64.to_bits());
    }

    #[cfg(feature = "rough-svg")]
    #[test]
    fn rounded_rect_cache_key_tracks_normalized_radius() {
        let seed = roughr::core::RoughJsSeed::new(1.0);
        let square = rounded_rect_rough_cache_key(100.0, 40.0, 0.0, seed);
        let rounded = rounded_rect_rough_cache_key(100.0, 40.0, 12.0, seed);
        let clamped = rounded_rect_rough_cache_key(100.0, 40.0, 100.0, seed);
        let max = rounded_rect_rough_cache_key(100.0, 40.0, 20.0, seed);

        assert_ne!(square, rounded);
        assert_eq!(clamped, max);
        assert_eq!(square.c, 0.0f64.to_bits());
        assert_eq!(rounded.c, 12.0f64.to_bits());
    }
}
