use super::super::metrics::architecture_estimate_service_bounds;
use crate::architecture::{ArchitectureCytoscapeServiceBounds, ArchitectureDiagramLayout};
use merman_model::families::architecture::{
    ArchitectureDiagramModel, ArchitectureNodeKind, ArchitectureNodeModel,
};
use merman_render_core::{
    Bounds, Result, root_svg,
    svg_css::PreparedLookDefs,
    svg_output::{BoundedSvgOutput, SvgOutput, timing::RenderTimings},
    theme_svg::elevation,
};

use super::super::labels::{svg_service_title_bounds, wrap_svg_words_to_lines};
#[cfg(feature = "layout-shoal")]
use super::ArchitectureCanonicalSvg;
#[cfg(feature = "layout-shoal")]
use super::edges::ArchitectureShoalPaint;
use super::edges::{ArchitectureEdgeRenderContext, push_architecture_edges};
use super::geometry::{GroupRect, GroupRectComputer, bounds_from_rect, extend_bounds};
use super::icons::ArchitectureNodeResources;
use super::nodes::{
    ArchitectureNodeRenderContext, GroupSurfaceStyle, push_architecture_group_surfaces,
    push_architecture_groups, push_architecture_services_and_junctions,
};
use super::root::{architecture_a11y_nodes, begin_architecture_document};
use super::settings::ArchitectureRenderSettings;
use super::viewport::{ArchitectureRootViewportContext, finalize_architecture_root_viewport};
use super::{ArchitectureEmitCheckpoints, ArchitectureSvgContext};

fn architecture_bounds_match_icon_rect(bounds: &Bounds, x: f64, y: f64, icon_size_px: f64) -> bool {
    const EPSILON: f64 = 1e-6;
    (bounds.min_x - x).abs() <= EPSILON
        && (bounds.min_y - y).abs() <= EPSILON
        && (bounds.max_x - (x + icon_size_px)).abs() <= EPSILON
        && (bounds.max_y - (y + icon_size_px)).abs() <= EPSILON
}

fn architecture_cached_service_child_bounds<'a>(
    service_bounds_by_id: &'a rustc_hash::FxHashMap<&str, &'a ArchitectureCytoscapeServiceBounds>,
    service: &ArchitectureNodeModel,
    x: f64,
    y: f64,
    icon_size_px: f64,
) -> Option<&'a ArchitectureCytoscapeServiceBounds> {
    let cached = service_bounds_by_id.get(service.id.as_str()).copied()?;
    if cached.in_group.as_deref() != service.in_group.as_deref() {
        return None;
    }
    if !architecture_bounds_match_icon_rect(&cached.body_bounds, x, y, icon_size_px) {
        return None;
    }
    Some(cached)
}

struct ArchitectureDrawingBounds<'a> {
    content_bounds: Option<Bounds>,
    junction_bounds: rustc_hash::FxHashMap<&'a str, Bounds>,
    group_rects: Vec<GroupRect<'a>>,
}

#[cfg(feature = "layout-shoal")]
impl<'a> ArchitectureDrawingBounds<'a> {
    fn from_shoal(
        layout: &ArchitectureDiagramLayout,
        model: &'a ArchitectureDiagramModel,
        geometry: &dyn ArchitectureCanonicalSvg,
    ) -> Self {
        let group_rects = model
            .groups
            .iter()
            .zip(0..geometry.group_count())
            .map(|(model_group, ordinal)| {
                let group = geometry.group(ordinal);
                GroupRect {
                    id: model_group.id.as_str(),
                    parent: group
                        .parent
                        .map(|index| model.groups[index as usize].id.as_str()),
                    x: group.x,
                    y: group.y,
                    w: group.width,
                    h: group.height,
                    icon: model_group.icon.as_deref(),
                    title: model_group.title.as_deref(),
                }
            })
            .collect();
        Self {
            content_bounds: layout.bounds.clone(),
            junction_bounds: Default::default(),
            group_rects,
        }
    }
}

fn architecture_legacy_bounds<'a>(
    layout: &ArchitectureDiagramLayout,
    model: &'a ArchitectureDiagramModel,
    node_xy: &rustc_hash::FxHashMap<&'a str, (f64, f64)>,
    settings: &ArchitectureRenderSettings,
    text_measurer: &dyn merman_render_core::text::TextMeasurer,
) -> ArchitectureDrawingBounds<'a> {
    let icon_size_px = settings.icon_size_px;
    let padding_px = settings.padding_px;
    let arch_font_size_px = settings.arch_font_size_px;
    let text_style = &settings.text_style;
    let compound_text_style = &settings.compound_text_style;

    // Mermaid Architecture uses `setupGraphViewbox()` which expands the viewBox based on the
    // SVG's `getBBox()` plus `architecture.padding`. Reconstruct that effective bbox from the
    // emitted geometry, cached Cytoscape bounds, and operation-owned text measurements.
    let mut content_bounds: Option<Bounds> = None;

    // Service/root text bounds use the exact tspan-height and middle-baseline operations. Compound
    // sizing stays on the separate Cytoscape child-bbox phases cached by layout; the two DOM
    // consumers intentionally do not share a vertical extent.

    let mut cached_service_bounds_by_id: rustc_hash::FxHashMap<
        &str,
        &ArchitectureCytoscapeServiceBounds,
    > = rustc_hash::FxHashMap::default();
    cached_service_bounds_by_id.reserve(layout.cytoscape_service_bounds.len());
    for bounds in &layout.cytoscape_service_bounds {
        cached_service_bounds_by_id.insert(bounds.id.as_str(), bounds);
    }

    let mut service_bounds: rustc_hash::FxHashMap<&str, Bounds> = rustc_hash::FxHashMap::default();
    for svc in model
        .nodes
        .iter()
        .filter(|node| node.node_type == ArchitectureNodeKind::Service)
    {
        let (x, y) = node_xy.get(svc.id.as_str()).copied().unwrap_or((0.0, 0.0));
        if svc.in_group.is_some()
            && let Some(cached) = architecture_cached_service_child_bounds(
                &cached_service_bounds_by_id,
                svc,
                x,
                y,
                icon_size_px,
            )
        {
            service_bounds.insert(svc.id.as_str(), cached.union_bounds.clone());
            extend_bounds(&mut content_bounds, cached.body_bounds.clone());
            continue;
        }

        let estimate = architecture_estimate_service_bounds(
            x,
            y,
            icon_size_px,
            arch_font_size_px,
            svc.title.as_deref(),
            text_measurer,
            compound_text_style,
            |title| {
                let lines =
                    wrap_svg_words_to_lines(title, icon_size_px * 1.5, text_measurer, text_style);
                svg_service_title_bounds(&lines, text_measurer, text_style)
            },
        );
        let b_full = if svc.in_group.is_some() {
            estimate
                .cytoscape_group_child_contribution
                .union_bounds
                .clone()
        } else {
            estimate.svg_root_bounds.clone()
        };
        // Group rectangles (compound nodes) are sized by Cytoscape to include service labels, so
        // extending the root `getBBox()` estimate with *in-group* label bounds can double-count
        // and inflate the final `viewBox` / `max-width` in parity-root comparisons.
        //
        // Keep full label bounds for group sizing, but only union label extents into the root
        // viewport bounds when the service is not inside a group.
        service_bounds.insert(svc.id.as_str(), b_full.clone());
        if svc.in_group.is_none() {
            extend_bounds(&mut content_bounds, estimate.svg_root_bounds);
        } else {
            extend_bounds(&mut content_bounds, estimate.emitted_icon_bounds);
        }
    }

    let mut junction_bounds: rustc_hash::FxHashMap<&str, Bounds> = rustc_hash::FxHashMap::default();
    for junction in model
        .nodes
        .iter()
        .filter(|node| node.node_type == ArchitectureNodeKind::Junction)
    {
        let (x, y) = node_xy
            .get(junction.id.as_str())
            .copied()
            .unwrap_or((0.0, 0.0));
        let b = bounds_from_rect(x, y, icon_size_px, icon_size_px);
        junction_bounds.insert(junction.id.as_str(), b.clone());
        extend_bounds(&mut content_bounds, b);
    }

    // Groups (outer rects, including nested groups).
    let mut child_groups: rustc_hash::FxHashMap<&str, Vec<&str>> = rustc_hash::FxHashMap::default();
    for g in &model.groups {
        if let Some(parent) = g.in_group.as_deref() {
            child_groups.entry(parent).or_default().push(g.id.as_str());
        }
    }
    for v in child_groups.values_mut() {
        v.sort_unstable();
    }

    let mut services_in_group: rustc_hash::FxHashMap<&str, Vec<&str>> =
        rustc_hash::FxHashMap::default();
    for svc in model
        .nodes
        .iter()
        .filter(|node| node.node_type == ArchitectureNodeKind::Service)
    {
        if let Some(parent) = svc.in_group.as_deref() {
            services_in_group
                .entry(parent)
                .or_default()
                .push(svc.id.as_str());
        }
    }
    for v in services_in_group.values_mut() {
        v.sort_unstable();
    }

    let mut junctions_in_group: rustc_hash::FxHashMap<&str, Vec<&str>> =
        rustc_hash::FxHashMap::default();
    for junction in model
        .nodes
        .iter()
        .filter(|node| node.node_type == ArchitectureNodeKind::Junction)
    {
        if let Some(parent) = junction.in_group.as_deref() {
            junctions_in_group
                .entry(parent)
                .or_default()
                .push(junction.id.as_str());
        }
    }
    for v in junctions_in_group.values_mut() {
        v.sort_unstable();
    }

    let mut group_rects_computer = GroupRectComputer::new(
        icon_size_px,
        padding_px,
        &services_in_group,
        &junctions_in_group,
        &child_groups,
        &service_bounds,
        &junction_bounds,
    );
    for g in &model.groups {
        let _ = group_rects_computer.compute(g.id.as_str());
    }

    let mut group_rects: Vec<GroupRect<'_>> = Vec::with_capacity(model.groups.len());
    for g in &model.groups {
        if let Some(b) = group_rects_computer.get(g.id.as_str()) {
            group_rects.push(GroupRect {
                id: g.id.as_str(),
                parent: g.in_group.as_deref(),
                x: b.min_x,
                y: b.min_y,
                w: (b.max_x - b.min_x).max(1.0),
                h: (b.max_y - b.min_y).max(1.0),
                icon: g.icon.as_deref(),
                title: g.title.as_deref(),
            });
            extend_bounds(&mut content_bounds, b.clone());
        }
    }
    ArchitectureDrawingBounds {
        content_bounds,
        junction_bounds,
        group_rects,
    }
}

pub fn render_architecture_diagram_svg_typed_with_config(
    artifact: &super::super::ArchitecturePreparedArtifact,
    model: &ArchitectureDiagramModel,
    effective_config: &merman_model::presentation::PresentationConfig,
    options: &ArchitectureSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    let layout = artifact.layout();
    let group_theme = artifact.group_theme();
    let timing = options.timing;
    let mut timings = RenderTimings::default();
    let total_timer = timing.start();
    let _g_render_svg = timing.section(&mut timings.render_svg);

    let diagram_id = options.diagram_id;
    #[cfg(feature = "layout-shoal")]
    let shoal = options.shoal.as_ref();
    #[cfg(feature = "layout-shoal")]
    let shoal_geometry = shoal.map(|shoal| shoal.geometry);
    let checkpoints = ArchitectureEmitCheckpoints::new(options.work_meter);
    checkpoints.checkpoint()?;
    let typography = group_theme.typography_theme();
    let binding = typography.css_binding();
    let native = group_theme.native_style();
    let legacy_neo = false;
    #[cfg(feature = "layout-shoal")]
    let legacy_neo = legacy_neo
        || (shoal_geometry.is_some()
            && native.is_none()
            && (effective_config.get_str("look") == Some("neo")
                || (!effective_config.explicit_config_owns_path("look")
                    && matches!(effective_config.get_str("theme"), Some("neo" | "neo-dark")))));
    let neo_node_fill = legacy_neo.then(|| {
        effective_config
            .get_str("themeVariables.mainBkg")
            .or_else(|| effective_config.get_str("themeVariables.primaryColor"))
            .unwrap_or("none")
    });
    let icon_ink = native.map(|style| style.icon_ink.as_str()).or_else(|| {
        legacy_neo.then(|| {
            effective_config
                .get_str("themeVariables.primaryTextColor")
                .unwrap_or(binding.common.text_color())
        })
    });
    let settings = ArchitectureRenderSettings::from_prepared(typography, native);
    let icon_size_px = settings.icon_size_px;
    let half_icon = settings.half_icon;
    let padding_px = settings.padding_px;
    let use_max_width = settings.use_max_width;

    let a11y = architecture_a11y_nodes(
        diagram_id,
        model.acc_title.as_deref(),
        model.acc_descr.as_deref(),
    );
    checkpoints.checkpoint()?;

    let mut node_xy: rustc_hash::FxHashMap<&str, (f64, f64)> = rustc_hash::FxHashMap::default();
    for n in &layout.nodes {
        node_xy.insert(n.id.as_str(), (n.x, n.y));
    }

    let text_measurer = options.text_measurer;

    let legacy_bounds =
        || architecture_legacy_bounds(layout, model, &node_xy, &settings, text_measurer);
    #[cfg(feature = "layout-shoal")]
    let drawing = shoal_geometry
        .map(|geometry| ArchitectureDrawingBounds::from_shoal(layout, model, geometry))
        .unwrap_or_else(legacy_bounds);
    #[cfg(not(feature = "layout-shoal"))]
    let drawing = legacy_bounds();
    let ArchitectureDrawingBounds {
        mut content_bounds,
        junction_bounds,
        group_rects,
    } = drawing;

    let is_empty = model.nodes.is_empty() && model.groups.is_empty() && model.edges.is_empty();
    #[cfg(feature = "layout-shoal")]
    let diagram_title = shoal.and_then(|_| {
        model
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(merman_render_core::entities::decode_svg_text_content_entities)
            .or_else(|| {
                options
                    .frontmatter_title
                    .map(str::trim)
                    .filter(|title| !title.is_empty())
                    .map(std::borrow::Cow::Borrowed)
            })
    });
    #[cfg(feature = "layout-shoal")]
    let is_empty = is_empty && diagram_title.is_none();

    let mut out = BoundedSvgOutput::new(options.work_meter);
    let root_viewport = &options.viewport;
    let root_document = begin_architecture_document(
        &mut out,
        root_viewport,
        diagram_id,
        |css| ArchitectureRenderSettings::write_stylesheet(css, diagram_id, binding, native),
        &a11y,
        use_max_width,
    )?;
    let look_defs = PreparedLookDefs::new(effective_config);
    let emit_shadow_defs = binding.common.references_builtin_drop_shadow();
    #[cfg(feature = "layout-shoal")]
    let emit_shadow_defs = emit_shadow_defs
        || legacy_neo
        || (shoal_geometry.is_some() && effective_config.get_str("look") == Some("neo"));
    if emit_shadow_defs {
        look_defs.write_shadow_defs(&mut out, diagram_id)?;
    }
    if look_defs.uses_gradient() {
        out.push_str("<defs>");
        look_defs.write_gradient(&mut out, diagram_id)?;
        out.push_str("</defs>");
    }
    checkpoints.checkpoint()?;
    let separate_group_surfaces = native.is_some();
    #[cfg(feature = "layout-shoal")]
    let separate_group_surfaces = separate_group_surfaces || shoal_geometry.is_some();
    if separate_group_surfaces {
        let native_inline;
        let surface = if let Some(native) = native {
            native_inline = format!("fill:{};stroke-dasharray:none;", native.group_fill);
            GroupSurfaceStyle::Native {
                inline: &native_inline,
                radius: native.group_radius,
            }
        } else {
            #[cfg(feature = "layout-shoal")]
            if legacy_neo {
                GroupSurfaceStyle::Neo {
                    fill: effective_config
                        .get_str("themeVariables.clusterBkg")
                        .unwrap_or("none"),
                    stroke_width: &binding.group_border_width,
                }
            } else {
                GroupSurfaceStyle::Classic
            }
            #[cfg(not(feature = "layout-shoal"))]
            GroupSurfaceStyle::Classic
        };
        push_architecture_group_surfaces(
            &mut out,
            diagram_id,
            &group_rects,
            surface,
            #[cfg(feature = "layout-shoal")]
            shoal_geometry.is_some(),
            checkpoints,
        )?;
    }
    if let Some(native) = native
        && !matches!(native.elevation, merman_theme_contract::v2::Elevation::Flat)
    {
        use kurbo::Shape;

        let card = kurbo::Rect::new(0.0, 0.0, icon_size_px, icon_size_px);
        let silhouette = kurbo::RoundedRect::from_rect(card, native.radius).to_path(0.1);
        let depth = elevation::bounds(&native.elevation, card);
        let mut depth_filters = elevation::DepthFilters::default();
        for (index, service) in model
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, node)| node.node_type == ArchitectureNodeKind::Service)
        {
            checkpoints.checkpoint()?;
            let (x, y) = node_xy
                .get(service.id.as_str())
                .copied()
                .unwrap_or((0.0, 0.0));
            let _ = depth_filters.write_depth(
                &mut out,
                &native.elevation,
                &format!("{}-architecture-service-{index}", diagram_id.semantic_str()),
                &silhouette,
                (x, y),
            );
            extend_bounds(
                &mut content_bounds,
                Bounds {
                    min_x: x + depth.x0,
                    min_y: y + depth.y0,
                    max_x: x + depth.x1,
                    max_y: y + depth.y1,
                },
            );
            out.checkpoint()?;
        }
    }
    out.push_str(r#"<g class="architecture-edges">"#);
    out.checkpoint()?;
    // Edge bounds and DOM emission live in `architecture/edges.rs`.
    {
        let mut edge_render_ctx = ArchitectureEdgeRenderContext {
            out: &mut out,
            diagram_id,
            layout,
            #[cfg(feature = "layout-shoal")]
            shoal: shoal.map(|shoal| ArchitectureShoalPaint {
                geometry: shoal.geometry,
                operation: shoal.operation,
                seed: merman_render_core::config::config_f64(effective_config, &["handDrawnSeed"])
                    .unwrap_or(0.0),
                caption_fill: shoal_caption_fill(effective_config, native, shoal.canvas_background),
            }),
            model,
            node_xy: &node_xy,
            settings: &settings,
            native,
            text_measurer,
            content_bounds: &mut content_bounds,
            junction_bounds: &junction_bounds,
            checkpoints,
        };
        push_architecture_edges(&mut edge_render_ctx)?;
    }
    out.push_str("</g>");
    out.checkpoint()?;

    {
        let mut node_render_ctx = ArchitectureNodeRenderContext {
            out: &mut out,
            diagram_id,
            #[cfg(feature = "layout-shoal")]
            shoal: shoal_geometry,
            #[cfg(feature = "layout-shoal")]
            layout_nodes: &layout.nodes,
            #[cfg(feature = "layout-shoal")]
            junction_dot_color: &binding.edge_color,
            model,
            node_xy: &node_xy,
            settings: &settings,
            native,
            neo_node_fill,
            icon_ink,
            text_measurer,
            resources: ArchitectureNodeResources {
                effective_config,
                icon_registry: options.icon_registry,
                work_meter: options.work_meter,
            },
            icon_scope_root: None,
            service_icon_scope_prefix: None,
            group_icon_scope_prefix: None,
            content_bounds: &mut content_bounds,
            checkpoints,
        };
        push_architecture_services_and_junctions(&mut node_render_ctx)?;
        push_architecture_groups(&mut node_render_ctx, &group_rects, !separate_group_surfaces)?;
    }

    #[cfg(feature = "layout-shoal")]
    if let Some(title) = diagram_title {
        push_architecture_diagram_title(
            &mut out,
            &title,
            options,
            &settings,
            native,
            &mut content_bounds,
        )?;
    }

    checkpoints.checkpoint()?;
    out.push_str("</svg>\n");
    out.checkpoint()?;

    let root_document = finalize_architecture_root_viewport(ArchitectureRootViewportContext {
        out: &mut out,
        root_viewport,
        root_document,
        content_bounds,
        padding_px,
        half_icon,
        icon_size_px,
        use_max_width,
        is_empty,
        trust_content_bounds: options.icon_registry.is_none(),
    })?;
    let rooted_svg = root_document.complete(out.finish()?)?;

    drop(_g_render_svg);

    timings.total = total_timer
        .map(merman_model::runtime::OperationTimer::elapsed)
        .unwrap_or_default();
    if timing.is_enabled() {
        eprintln!(
            "[render-timing] diagram=architecture total={:?} deserialize={:?} build_ctx={:?} viewbox={:?} render_svg={:?} finalize={:?}",
            timings.total,
            timings.deserialize_model,
            timings.build_ctx,
            timings.viewbox,
            timings.render_svg,
            timings.finalize_svg,
        );
    }

    Ok(rooted_svg)
}

#[cfg(feature = "layout-shoal")]
fn push_architecture_diagram_title(
    out: &mut impl SvgOutput,
    title: &str,
    options: &ArchitectureSvgContext<'_>,
    settings: &ArchitectureRenderSettings,
    native: Option<&super::super::ArchitectureNativeStyle>,
    bounds: &mut Option<Bounds>,
) -> Result<()> {
    use super::{escape_attr_into, fmt};
    use merman_render_core::{
        entities::decode_mermaid_entities_for_render_text,
        text::{
            TextStyle, WrapMode, svg_text_vertical_extents_px, svg_title_bbox_vertical_extents_px,
            try_measure_wrapped_text_with_line_metrics,
        },
        xml::escape_xml_raw_into,
    };

    const TITLE_GAP: f64 = 12.0;
    let mut style = settings.text_style.clone();
    let weight = native.map_or(700, |theme| theme.title_weight);
    style.font_weight = Some(weight.to_string());
    if let Some(theme) = native {
        style.font_family = Some(theme.title_family.clone());
    }
    let measurer = options.text_measurer;
    let work = options.work_meter;
    work.charge_emit_work(title.len())?;
    let title = decode_mermaid_entities_for_render_text(title);
    let measure_row = |row: &str, style: &TextStyle| -> Result<_> {
        work.charge_emit_work(row.len().saturating_add(1))?;
        let (left, right) = measurer.measure_svg_title_bbox_x(row, style);
        // Reserve both sides of the shared center even when a glyph overhang is asymmetric.
        Ok((2.0 * left.max(right), left + right))
    };
    let max_width = options
        .title_viewport_width
        .map(|width| (width - 2.0 * settings.padding_px).max(1.0));
    let (lines, widths, width) = if let Some(max_width) = max_width {
        let (wrapped, widths) = try_measure_wrapped_text_with_line_metrics(
            &title,
            &style,
            Some(max_width),
            WrapMode::SvgLikeSingleRun,
            measure_row,
        )?;
        (wrapped.lines, widths, wrapped.metrics.width)
    } else {
        let (width, text_length) = measure_row(&title, &style)?;
        (vec![title.into_owned()], vec![text_length], width)
    };
    let half_width = width / 2.0;
    let fallback = svg_title_bbox_vertical_extents_px(&style);
    let (mut ascent, mut descent) = (0.0_f64, 0.0_f64);
    for line in &lines {
        work.charge_emit_work(line.len().saturating_add(1))?;
        let (above, below) = svg_text_vertical_extents_px(measurer, line, &style, fallback);
        ascent = ascent.max(above.ceil());
        descent = descent.max(below.ceil());
    }
    let row_step = ascent + descent;
    let last_row_offset = lines.len().saturating_sub(1) as f64 * row_step;
    let (x, y) = bounds.as_ref().map_or((0.0, ascent), |body| {
        (
            body.min_x.midpoint(body.max_x),
            body.min_y - TITLE_GAP - descent - last_row_offset,
        )
    });
    extend_bounds(
        bounds,
        Bounds {
            min_x: x - half_width,
            min_y: y - ascent,
            max_x: x + half_width,
            max_y: y + last_row_offset + descent,
        },
    );
    let _ = write!(
        out,
        r#"<text class="architectureDiagramTitleText" text-anchor="middle" x="{}" y="{}" font-size="{}" font-weight="{weight}""#,
        fmt(x),
        fmt(y),
        fmt(style.font_size),
    );
    if let [width] = widths.as_slice() {
        push_title_text_length(out, *width);
    }
    if let Some(family) = &style.font_family {
        out.push_str(r#" font-family=""#);
        escape_attr_into(out, family);
        out.push('"');
    }
    if let Some(theme) = native {
        out.push_str(r#" fill=""#);
        escape_attr_into(out, &theme.title_ink);
        out.push('"');
    }
    out.push('>');
    if let [line] = lines.as_slice() {
        escape_xml_raw_into(out, line);
    } else {
        for (index, (line, width)) in lines.iter().zip(widths).enumerate() {
            let _ = write!(
                out,
                r#"<tspan x="{}" y="{}""#,
                fmt(x),
                fmt(y + index as f64 * row_step),
            );
            push_title_text_length(out, width);
            out.push('>');
            escape_xml_raw_into(out, line);
            out.push_str("</tspan>");
            out.checkpoint()?;
        }
    }
    out.push_str("</text>");
    out.checkpoint()
}

#[cfg(feature = "layout-shoal")]
fn push_title_text_length(out: &mut impl SvgOutput, width: f64) {
    if width.is_finite() && width > 0.0 {
        // Font substitution can otherwise make the browser's title wider than the viewport.
        let _ = write!(
            out,
            r#" textLength="{}" lengthAdjust="spacingAndGlyphs""#,
            super::fmt(width),
        );
    }
}

#[cfg(feature = "layout-shoal")]
fn shoal_caption_fill<'a>(
    config: &'a merman_model::presentation::PresentationConfig,
    native: Option<&super::super::ArchitectureNativeStyle>,
    canvas: Option<merman_theme_contract::v2::Color>,
) -> std::borrow::Cow<'a, str> {
    use merman_theme_contract::v2::EdgeLabelBackground;
    use std::borrow::Cow;

    if config.explicit_config_owns_path("themeVariables.edgeLabelBackground")
        && let Some(fill) = config.get_str("themeVariables.edgeLabelBackground")
    {
        return Cow::Borrowed(fill);
    }
    if let Some(native) = native {
        let fill = match native.edge_label_bg {
            EdgeLabelBackground::Auto | EdgeLabelBackground::Canvas => {
                canvas.unwrap_or(native.edge_label_fill)
            }
            EdgeLabelBackground::Pill | EdgeLabelBackground::Transparent => native.edge_label_fill,
        };
        Cow::Owned(fill.to_string())
    } else if let Some(canvas) = canvas {
        Cow::Owned(canvas.to_string())
    } else {
        Cow::Borrowed(
            config
                .get_str("themeVariables.edgeLabelBackground")
                .unwrap_or("#fff"),
        )
    }
}
