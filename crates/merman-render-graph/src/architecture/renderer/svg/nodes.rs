use merman_model::families::architecture::{
    ArchitectureDiagramModel, ArchitectureNodeKind, ArchitectureNodeModel,
};
use merman_render_core::icon_registry::{IconIdScope, IconIdScopePrefix};
use merman_render_core::text::TextMeasurer;
use merman_render_core::theme_svg::viewport::ViewportSolver;
use merman_render_core::xml::escape_attr_display;
use merman_render_core::{Bounds, Result};

use super::super::labels::{
    architecture_svg_text_terminal_bounds, svg_service_title_bounds,
    wrap_svg_words_to_lines_controlled,
};
#[cfg(feature = "layout-shoal")]
use super::ArchitectureCanonicalSvg;
use super::ArchitectureEmitCheckpoints;
use super::geometry::{GroupRect, bounds_from_rect, extend_bounds, translate_bounds};
use super::icons::{
    ArchitectureNodeResources, arch_icon_needs_id_scope, write_arch_icon_svg,
    write_arch_icon_svg_with_registry,
};
use super::labels::{write_architecture_centered_text, write_svg_text_lines_with_widths};
use super::settings::ArchitectureRenderSettings;
use super::viewport::ArchitectureViewport;
use super::{SvgDiagramId, SvgOutput, escape_attr_into, fmt};

pub(super) struct ArchitectureNodeRenderContext<'a, 'work, O: SvgOutput> {
    pub(super) out: &'a mut O,
    pub(super) diagram_id: SvgDiagramId<'a>,
    pub(super) model: &'a ArchitectureDiagramModel,
    #[cfg(feature = "layout-shoal")]
    pub(super) shoal: Option<&'a dyn ArchitectureCanonicalSvg>,
    #[cfg(feature = "layout-shoal")]
    pub(super) layout_nodes: &'a [merman_render_core::LayoutNode],
    #[cfg(feature = "layout-shoal")]
    pub(super) junction_dot_color: &'a str,
    pub(super) node_xy: &'a rustc_hash::FxHashMap<&'a str, (f64, f64)>,
    pub(super) settings: &'a ArchitectureRenderSettings,
    pub(super) native: Option<&'a super::super::ArchitectureNativeStyle>,
    pub(super) neo_node_fill: Option<&'a str>,
    pub(super) icon_ink: Option<&'a str>,
    pub(super) text_measurer: &'a dyn TextMeasurer,
    pub(super) resources: ArchitectureNodeResources<'a>,
    pub(super) icon_scope_root: Option<IconIdScopePrefix>,
    pub(super) service_icon_scope_prefix: Option<IconIdScopePrefix>,
    pub(super) group_icon_scope_prefix: Option<IconIdScopePrefix>,
    pub(super) viewport: &'a mut ArchitectureViewport<'work>,
    pub(super) checkpoints: ArchitectureEmitCheckpoints<'a>,
}

fn architecture_service_has_icon_text(service: &ArchitectureNodeModel) -> bool {
    // Mermaid@12.3.0 svgDraw.ts uses string truthiness before sanitizing iconText:
    // an empty string falls back to the background, while whitespace selects the icon branch.
    service.icon.is_none()
        && service
            .icon_text
            .as_deref()
            .is_some_and(|text| !text.is_empty())
}

fn architecture_icon_scope(
    root: &mut Option<IconIdScopePrefix>,
    branch: &mut Option<IconIdScopePrefix>,
    diagram_id: SvgDiagramId<'_>,
    branch_name: &'static str,
    local_id: &str,
    work_meter: &merman_render_core::resources::OperationWorkMeter,
) -> merman_render_core::Result<IconIdScope> {
    let root_prefix = match *root {
        Some(prefix) => prefix,
        None => {
            let prefix = IconIdScopePrefix::from_parts(&[diagram_id.semantic_str()], work_meter)?;
            *root = Some(prefix);
            prefix
        }
    };
    let branch_prefix = match *branch {
        Some(prefix) => prefix,
        None => {
            let prefix = root_prefix.extend_parts(&[branch_name], work_meter)?;
            *branch = Some(prefix);
            prefix
        }
    };
    branch_prefix
        .scope_parts(&[local_id, "-icon"], work_meter)
        .map_err(Into::into)
}

fn write_diagram_service_id(
    out: &mut impl SvgOutput,
    diagram_id: SvgDiagramId<'_>,
    service_id: &str,
) {
    let _ = write!(out, "{diagram_id}");
    out.push_str("-service-");
    escape_attr_into(out, service_id);
}

fn write_diagram_node_id(out: &mut impl SvgOutput, diagram_id: SvgDiagramId<'_>, node_id: &str) {
    let _ = write!(out, "{diagram_id}");
    out.push_str("-node-");
    escape_attr_into(out, node_id);
}

pub(super) fn push_architecture_services_and_junctions<O: SvgOutput>(
    ctx: &mut ArchitectureNodeRenderContext<'_, '_, O>,
) -> merman_render_core::Result<()> {
    let checkpoints = ctx.checkpoints;
    checkpoints.checkpoint()?;
    let out = &mut *ctx.out;
    let diagram_id = ctx.diagram_id;
    let model = ctx.model;
    let node_xy = ctx.node_xy;
    let settings = ctx.settings;
    let native = ctx.native;
    let text_measurer = ctx.text_measurer;
    let resources = &ctx.resources;
    let work_meter = resources.work_meter;
    let viewport = &mut *ctx.viewport;
    let icon_scope_root = &mut ctx.icon_scope_root;
    let service_icon_scope_prefix = &mut ctx.service_icon_scope_prefix;
    if model.nodes.is_empty() {
        out.push_str(r#"<g class="architecture-services"/>"#);
    } else {
        out.push_str(r#"<g class="architecture-services">"#);
        for (ordinal, (_node_index, svc)) in model
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.node_type == ArchitectureNodeKind::Service)
            .enumerate()
        {
            checkpoints.checkpoint()?;
            let (x, y) = node_xy.get(svc.id.as_str()).copied().unwrap_or((0.0, 0.0));

            out.push_str(r#"<g id=""#);
            write_diagram_service_id(out, diagram_id, &svc.id);
            checkpoints.checkpoint()?;
            let _ = write!(
                out,
                r#"" class="architecture-service" transform="translate({x},{y})""#,
                x = fmt(x),
                y = fmt(y)
            );
            #[cfg(feature = "layout-shoal")]
            if ctx.shoal.is_some() {
                super::write_geometry_attrs(out, "node", &svc.id);
            }
            out.push('>');

            let service_rect =
                || bounds_from_rect(x, y, settings.icon_size_px, settings.icon_size_px);
            let palette = native.and_then(|native| native.node_palette.as_ref());
            let ordinal_ink = palette.map(|palette| palette.fill_ink(ordinal).to_string());
            let icon_ink = ordinal_ink.as_deref().or(ctx.icon_ink);
            if let Some(native) = native {
                let fill = palette.map(|palette| palette.fill(ordinal).to_string());
                let stroke = palette.map(|palette| palette.ink(ordinal).to_string());
                let _ = write!(
                    out,
                    r#"<rect class="architecture-native-service-card" width="{size}" height="{size}" rx="{radius}" ry="{radius}" fill="{}" stroke="{}" stroke-width="{}"/>"#,
                    escape_attr_display(fill.as_deref().unwrap_or(&native.node_fill)),
                    escape_attr_display(stroke.as_deref().unwrap_or(&native.node_stroke)),
                    fmt(native.stroke_width),
                    size = fmt(settings.icon_size_px),
                    radius = fmt(native.radius),
                );
                viewport.include(service_rect(), native.stroke_width / 2.0)?;
                checkpoints.checkpoint()?;
            } else if let Some(fill) = ctx.neo_node_fill {
                // Keep registered icons and text outside the common Neo shape selectors.
                let _ = write!(
                    out,
                    r#"<g class="node" data-look="neo"><rect width="{size}" height="{size}" fill="{}"/></g>"#,
                    escape_attr_display(fill),
                    size = fmt(settings.icon_size_px),
                );
                if let ArchitectureViewport::Painted(viewport) = viewport {
                    // The common Neo rect selector supplies a stroke with the SVG default width.
                    include_surface(viewport, service_rect(), 0.5, settings.neo_shadow_outsets)?;
                }
            }

            let has_icon_text = architecture_service_has_icon_text(svc);
            let legacy_title = |out: &mut O,
                                viewport: &mut ArchitectureViewport<'_>|
             -> Result<()> {
                if let Some(title) = svc
                    .title
                    .as_deref()
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                {
                    let painted = if let ArchitectureViewport::Painted(painted) = viewport {
                        work_meter.charge_emit_work(title.len())?;
                        Some(painted)
                    } else {
                        None
                    };
                    let style = &settings.text_style;
                    let size = settings.icon_size_px;
                    let lines = wrap_svg_words_to_lines_controlled(
                        title,
                        size * 1.5,
                        text_measurer,
                        style,
                        work_meter,
                    )?;
                    write_architecture_centered_text(out, &lines, settings.half_icon, size);
                    if let Some(painted) = painted
                        && let Some(bounds) = svg_service_title_bounds(&lines, text_measurer, style)
                    {
                        painted.include(
                            translate_bounds(bounds, x + settings.half_icon, y + size),
                            0.0,
                        )?;
                    }
                }
                Ok(())
            };
            #[cfg(feature = "layout-shoal")]
            if let Some(geometry) = ctx.shoal {
                if let Some(title) = geometry.service_title(_node_index) {
                    write_architecture_centered_text(
                        out,
                        title.lines,
                        title.anchor.x - x,
                        title.anchor.y - y,
                    );
                    viewport.include(title.bounds, 0.0)?;
                }
            } else {
                legacy_title(out, viewport)?;
            }
            #[cfg(not(feature = "layout-shoal"))]
            legacy_title(out, viewport)?;

            out.push_str("<g>");
            match (svc.icon.as_deref(), svc.icon_text.as_deref()) {
                (Some(icon), _) => {
                    out.push_str("<g>");
                    if arch_icon_needs_id_scope(icon, resources.icon_registry.is_some()) {
                        let id_scope = architecture_icon_scope(
                            icon_scope_root,
                            service_icon_scope_prefix,
                            diagram_id,
                            "-service-",
                            &svc.id,
                            work_meter,
                        )?;
                        write_arch_icon_svg_with_registry(
                            out,
                            icon,
                            settings.icon_size_px,
                            id_scope,
                            resources,
                            icon_ink,
                        )?;
                    } else {
                        write_arch_icon_svg(out, icon, settings.icon_size_px, None, icon_ink)?;
                    }
                    out.push_str("</g>");
                }
                (None, Some(icon_text)) if has_icon_text => {
                    out.push_str("<g>");
                    write_arch_icon_svg(out, "blank", settings.icon_size_px, None, icon_ink)?;
                    out.push_str("</g>");

                    // Mermaid computes `iconText` clamp from the DOM `font-size` applied to the
                    // foreignObject content. That content inherits the diagram root CSS size;
                    // `architecture.fontSize` remains a separate Cytoscape-layout setting.
                    // svgDraw.ts strips every nondigit before parseInt: 0.5px becomes 5.
                    // Apply that source quirk only to the clamp divisor, retaining actual
                    // fractional sizes for CSS and glyph measurement and zero-sized boxes.
                    let clamp_font_size = fmt(settings.text_style.font_size)
                        .to_string()
                        .chars()
                        .filter(char::is_ascii_digit)
                        .collect::<String>()
                        .parse::<f64>()
                        .unwrap_or(f64::NAN);
                    let line_clamp = ((settings.icon_size_px - 2.0) / clamp_font_size).floor();
                    let line_clamp = if line_clamp == f64::INFINITY {
                        "Infinity".to_owned()
                    } else if line_clamp == f64::NEG_INFINITY {
                        "-Infinity".to_owned()
                    } else if line_clamp == 0.0 {
                        "0".to_owned()
                    } else {
                        line_clamp.to_string()
                    };
                    let parse_work = std::cell::Cell::new(0);
                    let sink = merman_render_core::html::HtmlSanitizeSink::new(
                        work_meter
                            .policy()
                            .value(merman_render_core::resources::ResourceLimitId::MaxSvgBytes)
                            .unwrap_or(usize::MAX),
                        work_meter,
                        &parse_work,
                        merman_model::OperationPhase::Emit,
                    );
                    let sanitized = merman_render_core::html::resolve_svg_fragment(
                        merman_markup::sanitize::sanitize_xhtml_in_svg_context_with_sink(
                            icon_text.trim(),
                            resources.effective_config.as_config(),
                            &sink,
                        ),
                        work_meter,
                    )?;
                    let _ = write!(
                        out,
                        r#"<g><foreignObject width="{w}" height="{h}"><div class="node-icon-text" style="height: {h}px;" xmlns="http://www.w3.org/1999/xhtml"><div style="-webkit-line-clamp: {clamp};"#,
                        w = fmt(settings.icon_size_px),
                        h = fmt(settings.icon_size_px),
                        clamp = line_clamp,
                    );
                    if let Some(ink) = ordinal_ink.as_deref() {
                        let _ = write!(out, "color:{ink};");
                    } else if ctx.neo_node_fill.is_some()
                        && let Some(ink) =
                            icon_ink.and_then(|ink| merman_model::css_color::parse(ink.trim()))
                    {
                        let [r, g, b, a] = ink.rgba.to_rgba8();
                        let ink = merman_theme_contract::v2::Color::rgba(r, g, b, a);
                        let _ = write!(out, "color:{ink};");
                    }
                    out.push_str(r#"">"#);
                    out.push_str(&sanitized);
                    out.push_str("</div></div></foreignObject></g>");
                }
                (None, _) if native.is_none() && ctx.neo_node_fill.is_none() => {
                    const CORNER: f64 = 5.0;
                    let size = settings.icon_size_px;
                    let inner = size - CORNER;
                    out.push_str(r#"<path class="node-bkg" id=""#);
                    write_diagram_node_id(out, diagram_id, &svc.id);
                    checkpoints.checkpoint()?;
                    out.push('"');
                    let _ = write!(
                        out,
                        r#" d="M0,{s} V{corner} Q0,0 {corner},0 H{inner_s} Q{s},0 {s},{corner} V{s} Z"/>"#,
                        s = fmt(size),
                        corner = fmt(CORNER),
                        inner_s = fmt(inner),
                    );
                    if let ArchitectureViewport::Painted(viewport) = viewport {
                        viewport.include(
                            Bounds {
                                min_x: x + inner.min(0.0),
                                min_y: y,
                                max_x: x + size.max(CORNER),
                                max_y: y + size.max(CORNER),
                            },
                            settings.group_stroke_outset,
                        )?;
                    }
                }
                _ => {}
            }
            if (svc.icon.is_some() || has_icon_text)
                && let ArchitectureViewport::Painted(viewport) = viewport
            {
                // Both the nested icon SVG and the author's foreignObject have this viewport.
                viewport.include(service_rect(), 0.0)?;
            }
            out.push_str("</g>");

            out.push_str("</g>");
            out.checkpoint()?;
        }

        for (_node_index, junction) in model
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.node_type == ArchitectureNodeKind::Junction)
        {
            checkpoints.checkpoint()?;
            let (x, y) = node_xy
                .get(junction.id.as_str())
                .copied()
                .unwrap_or((0.0, 0.0));

            let _ = write!(
                out,
                r#"<g class="architecture-junction" transform="translate({x},{y})""#,
                x = fmt(x),
                y = fmt(y),
            );
            #[cfg(feature = "layout-shoal")]
            if ctx.shoal.is_some() {
                super::write_geometry_attrs(out, "node", &junction.id);
            }
            out.push_str(r#"><g><rect id=""#);
            write_diagram_node_id(out, diagram_id, &junction.id);
            checkpoints.checkpoint()?;
            #[cfg(feature = "layout-shoal")]
            if let Some((width, height, diameter)) = ctx.shoal.and_then(|geometry| {
                let bounds = ctx
                    .layout_nodes
                    .get(_node_index)
                    .filter(|node| node.id == junction.id);
                geometry
                    .junction_diameter(_node_index)
                    .or_else(|| {
                        let node = bounds?;
                        (node.width < settings.icon_size_px).then_some(node.width)
                    })
                    .map(|diameter| {
                        let (width, height) =
                            bounds.map_or((diameter, diameter), |node| (node.width, node.height));
                        (width, height, diameter)
                    })
            }) && diameter >= 0.0
            {
                if diameter == 0.0 {
                    out.push_str(r#"" fill-opacity="0" width="0" height="0"/></g></g>"#);
                } else {
                    let _ = write!(
                        out,
                        r#"" width="{width}" height="{height}" rx="{radius}" fill="{}"/></g></g>"#,
                        escape_attr_display(ctx.junction_dot_color),
                        width = fmt(width),
                        height = fmt(height),
                        radius = fmt(diameter / 2.0),
                    );
                    viewport.include(bounds_from_rect(x, y, width, height), 0.0)?;
                }
                out.checkpoint()?;
                continue;
            }
            let _ = write!(
                out,
                r#"" fill-opacity="0" width="{s}" height="{s}"/></g></g>"#,
                s = fmt(settings.icon_size_px)
            );
            out.checkpoint()?;
        }
        out.push_str("</g>");
    }
    out.checkpoint()?;
    Ok(())
}

fn include_surface(
    viewport: &mut ViewportSolver<'_>,
    bounds: Bounds,
    stroke_outset: f64,
    [left, top, right, bottom]: [f64; 4],
) -> Result<()> {
    let mut bounds = bounds;
    bounds.min_x -= left;
    bounds.min_y -= top;
    bounds.max_x += right;
    bounds.max_y += bottom;
    viewport.include(bounds, stroke_outset)
}

#[derive(Clone, Copy)]
pub(super) enum GroupSurfaceStyle<'a> {
    Classic,
    Native {
        inline: &'a str,
        radius: f64,
    },
    #[cfg(feature = "layout-shoal")]
    Neo {
        fill: &'a str,
        stroke_width: &'a str,
    },
}

fn push_architecture_group_surface(
    out: &mut impl SvgOutput,
    diagram_id: SvgDiagramId<'_>,
    group: &GroupRect<'_>,
    style: GroupSurfaceStyle<'_>,
    #[cfg(feature = "layout-shoal")] shoal: bool,
) -> merman_render_core::Result<()> {
    #[cfg(feature = "layout-shoal")]
    if matches!(style, GroupSurfaceStyle::Neo { .. }) {
        out.push_str(r#"<g class="cluster" data-look="neo">"#);
    }
    let _ = write!(out, r#"<rect id="{diagram_id}-group-"#);
    escape_attr_into(out, group.id);
    let _ = write!(
        out,
        r#"" x="{x}" y="{y}" width="{w}" height="{h}""#,
        x = fmt(group.x),
        y = fmt(group.y),
        w = fmt(group.w.max(1.0)),
        h = fmt(group.h.max(1.0)),
    );
    match style {
        GroupSurfaceStyle::Classic => out.push_str(r#" class="node-bkg""#),
        GroupSurfaceStyle::Native { inline, radius } => {
            let _ = write!(
                out,
                r#" class="node-bkg" rx="{radius}" ry="{radius}" style="{}""#,
                escape_attr_display(inline),
                radius = fmt(radius),
            );
        }
        #[cfg(feature = "layout-shoal")]
        GroupSurfaceStyle::Neo { fill, stroke_width } => {
            let _ = write!(
                out,
                r#" fill="{}" stroke-width="{}""#,
                escape_attr_display(fill),
                escape_attr_display(stroke_width),
            );
        }
    }
    #[cfg(feature = "layout-shoal")]
    if shoal {
        super::write_geometry_attrs(out, "cluster", group.id);
    }
    out.push_str("/>");
    #[cfg(feature = "layout-shoal")]
    if matches!(style, GroupSurfaceStyle::Neo { .. }) {
        out.push_str("</g>");
    }
    out.checkpoint()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn push_architecture_group_surfaces(
    out: &mut impl SvgOutput,
    diagram_id: SvgDiagramId<'_>,
    group_rects: &[GroupRect<'_>],
    style: GroupSurfaceStyle<'_>,
    #[cfg(feature = "layout-shoal")] shoal: bool,
    viewport: &mut ViewportSolver<'_>,
    settings: &ArchitectureRenderSettings,
    checkpoints: ArchitectureEmitCheckpoints<'_>,
) -> merman_render_core::Result<()> {
    checkpoints.checkpoint()?;
    if group_rects.is_empty() {
        return Ok(());
    }
    checkpoints.work_meter.charge_emit_work(group_rects.len())?;
    out.push_str(r#"<g class="architecture-group-surfaces">"#);
    out.checkpoint()?;
    let mut pending: rustc_hash::FxHashMap<_, _> =
        group_rects.iter().map(|group| (group.id, *group)).collect();
    let mut ancestors = Vec::new();
    let shadow_outsets = [0.0; 4];
    #[cfg(feature = "layout-shoal")]
    let shadow_outsets = if matches!(style, GroupSurfaceStyle::Neo { .. }) {
        settings.neo_shadow_outsets
    } else {
        shadow_outsets
    };
    for group in group_rects {
        let mut next = Some(group.id);
        while let Some(group) = next.and_then(|id| pending.remove(id)) {
            checkpoints.checkpoint()?;
            next = group.parent;
            ancestors.push(group);
        }
        for group in ancestors.drain(..).rev() {
            push_architecture_group_surface(
                out,
                diagram_id,
                &group,
                style,
                #[cfg(feature = "layout-shoal")]
                shoal,
            )?;
            include_surface(
                viewport,
                bounds_from_rect(group.x, group.y, group.w.max(1.0), group.h.max(1.0)),
                settings.group_stroke_outset,
                shadow_outsets,
            )?;
        }
    }
    out.push_str("</g>");
    out.checkpoint()
}

pub(super) fn push_architecture_groups<'a, O: SvgOutput>(
    ctx: &mut ArchitectureNodeRenderContext<'a, '_, O>,
    group_rects: &[GroupRect<'a>],
    emit_surfaces: bool,
) -> merman_render_core::Result<()> {
    let checkpoints = ctx.checkpoints;
    checkpoints.checkpoint()?;
    let out = &mut *ctx.out;
    let settings = ctx.settings;
    let text_measurer = ctx.text_measurer;
    let viewport = &mut *ctx.viewport;
    let resources = &ctx.resources;
    let icon_scope_root = &mut ctx.icon_scope_root;
    let group_icon_scope_prefix = &mut ctx.group_icon_scope_prefix;

    if ctx.model.groups.is_empty() {
        out.push_str(r#"<g class="architecture-groups"/>"#);
    } else {
        out.push_str(r#"<g class="architecture-groups">"#);

        let groups = group_rects.iter();
        #[cfg(feature = "layout-shoal")]
        let groups = groups.enumerate();
        for grp in groups {
            #[cfg(feature = "layout-shoal")]
            let (group_index, grp) = grp;
            checkpoints.checkpoint()?;
            let x = grp.x;
            let y = grp.y;
            let w = grp.w;
            let h = grp.h;
            let group_icon_size_px = settings.group_icon_size_px;
            let x1 = x - settings.half_icon;
            let y1 = y - settings.half_icon;
            #[cfg(feature = "layout-shoal")]
            let canonical = ctx.shoal.map(|geometry| geometry.group(group_index));

            if emit_surfaces {
                push_architecture_group_surface(
                    out,
                    ctx.diagram_id,
                    grp,
                    GroupSurfaceStyle::Classic,
                    #[cfg(feature = "layout-shoal")]
                    false,
                )?;
            }
            out.push_str("<g>");

            let mut shifted_x1 = x1;
            let mut shifted_y1 = y1;
            let icon = grp.icon.map(str::trim).filter(|t| !t.is_empty());
            let legacy_icon_at = (x1 + settings.half_icon + 1.0, y1 + settings.half_icon + 1.0);
            #[cfg(feature = "layout-shoal")]
            let icon_at = canonical.as_ref().map_or(Some(legacy_icon_at), |group| {
                group.icon_origin.as_ref().map(|p| (p.x, p.y))
            });
            #[cfg(not(feature = "layout-shoal"))]
            let icon_at = Some(legacy_icon_at);
            let icon_at = icon_at.filter(|_| {
                group_icon_size_px > 0.0 || matches!(viewport, ArchitectureViewport::Classic(_))
            });
            if let Some((icon, (icon_x, icon_y))) = icon.zip(icon_at) {
                let _ = write!(
                    out,
                    r#"<g transform="translate({x}, {y})"><g>"#,
                    x = fmt(icon_x),
                    y = fmt(icon_y)
                );
                if arch_icon_needs_id_scope(icon, resources.icon_registry.is_some()) {
                    let id_scope = architecture_icon_scope(
                        icon_scope_root,
                        group_icon_scope_prefix,
                        ctx.diagram_id,
                        "-group-",
                        grp.id,
                        resources.work_meter,
                    )?;
                    write_arch_icon_svg_with_registry(
                        out,
                        icon,
                        group_icon_size_px,
                        id_scope,
                        resources,
                        ctx.icon_ink,
                    )?;
                } else {
                    write_arch_icon_svg(out, icon, group_icon_size_px, None, ctx.icon_ink)?;
                }
                out.push_str("</g></g>");
                if let ArchitectureViewport::Painted(viewport) = viewport {
                    viewport.include(
                        bounds_from_rect(icon_x, icon_y, group_icon_size_px, group_icon_size_px),
                        0.0,
                    )?;
                }
                shifted_x1 += group_icon_size_px;
                // Mermaid uses `architecture.fontSize` for this alignment tweak (not the global SVG
                // font size used for label rendering).
                shifted_y1 += settings.arch_font_size_px / 2.0 - 3.0;
            }

            let legacy_lines;
            #[cfg(feature = "layout-shoal")]
            let placed_title = ctx.shoal.map(|geometry| {
                geometry
                    .group_title(group_index)
                    .map(|title| (title.lines, title.anchor.x, title.anchor.y, title.bounds))
            });
            #[cfg(not(feature = "layout-shoal"))]
            let placed_title = None;
            let title_plan = if let Some(title) = placed_title {
                title
            } else if let Some(title) = grp.title.map(str::trim).filter(|title| !title.is_empty()) {
                legacy_lines = wrap_svg_words_to_lines_controlled(
                    title,
                    w,
                    text_measurer,
                    &settings.text_style,
                    resources.work_meter,
                )?;
                let title_x = shifted_x1 + settings.half_icon + 4.0;
                let title_y = shifted_y1 + settings.half_icon + 2.0;
                let terminal_bounds = architecture_svg_text_terminal_bounds(
                    &legacy_lines,
                    title_x,
                    title_y,
                    text_measurer,
                    &settings.text_style,
                );
                Some((legacy_lines.as_slice(), title_x, title_y, terminal_bounds))
            } else {
                None
            };
            if let Some((lines, title_x, title_y, terminal_bounds)) = title_plan {
                if terminal_bounds.max_x > terminal_bounds.min_x {
                    match viewport {
                        ArchitectureViewport::Classic(content) => {
                            // Preserve Mermaid's compound height while accounting for title width.
                            extend_bounds(
                                content,
                                Bounds {
                                    min_y: y,
                                    max_y: y + h,
                                    ..terminal_bounds
                                },
                            );
                        }
                        ArchitectureViewport::Painted(viewport) => {
                            viewport.include(terminal_bounds, 0.0)?;
                        }
                    }
                }
                let _ = write!(
                    out,
                    r#"<g dy="1em" alignment-baseline="middle" dominant-baseline="start" text-anchor="start" transform="translate({x}, {y})""#,
                    x = fmt(title_x),
                    y = fmt(title_y)
                );
                #[cfg(feature = "layout-shoal")]
                if canonical.is_some() {
                    super::write_geometry_attrs(out, "cluster-label", grp.id);
                }
                out.push_str(r#"><g><rect class="background" style="stroke: none"/>"#);
                let widths = &[][..];
                #[cfg(feature = "layout-shoal")]
                let widths = ctx.shoal.map_or(widths, |geometry| {
                    geometry.group_title_row_widths(group_index)
                });
                write_svg_text_lines_with_widths(out, lines, widths);
                out.push_str("</g></g>");
            }

            out.push_str("</g>");
            out.checkpoint()?;
        }

        out.push_str("</g>");
    }
    out.checkpoint()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::architecture::renderer::with_test_svg_id;

    #[test]
    fn architecture_group_surfaces_order_forward_parents_before_descendants() {
        let group = |id, parent| GroupRect {
            id,
            parent,
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 100.0,
            icon: None,
            title: None,
        };
        let groups = [
            group("leaf", Some("inner")),
            group("outer", None),
            group("inner", Some("outer")),
        ];
        let mut svg = String::new();
        with_test_svg_id("architecture", |diagram_id, work_meter| {
            let config = merman_model::presentation::PresentationConfig::empty_object();
            let typography =
                crate::architecture::renderer::ArchitectureTypographyThemePlan::resolve(
                    &config, None,
                );
            let mut viewport = ViewportSolver::new(work_meter);
            push_architecture_group_surfaces(
                &mut svg,
                diagram_id,
                &groups,
                GroupSurfaceStyle::Native {
                    inline: "fill:#123456;",
                    radius: 0.0,
                },
                #[cfg(feature = "layout-shoal")]
                false,
                &mut viewport,
                &ArchitectureRenderSettings::from_prepared(&typography, None),
                ArchitectureEmitCheckpoints::new(work_meter),
            )
            .unwrap();
        });
        let document = roxmltree::Document::parse(&svg).unwrap();
        let ids = document
            .root_element()
            .children()
            .filter_map(|node| node.attribute("id"))
            .collect::<Vec<_>>();
        assert_eq!(
            ids,
            [
                "architecture-group-outer",
                "architecture-group-inner",
                "architecture-group-leaf",
            ]
        );
    }
}
