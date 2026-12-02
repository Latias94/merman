use super::super::metrics::architecture_estimate_service_bounds;
use crate::architecture::{ArchitectureCytoscapeServiceBounds, ArchitectureDiagramLayout};
use merman_model::families::architecture::{
    ArchitectureDiagramModel, ArchitectureNodeKind, ArchitectureNodeModel,
};
use merman_render_core::{
    Bounds, Result, root_svg,
    svg_css::PreparedLookDefs,
    svg_output::{BoundedSvgOutput, SvgOutput, timing::RenderTimings},
    theme_svg::{
        elevation,
        viewport::{MeasuredTitle, ViewportSolver},
    },
};

use super::super::labels::{svg_service_title_bounds, wrap_svg_words_to_lines_controlled};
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
use super::viewport::{
    ArchitectureRootViewportContext, ArchitectureViewport, finalize_architecture_root_viewport,
};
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

struct ArchitectureDrawingGeometry<'a> {
    junction_bounds: rustc_hash::FxHashMap<&'a str, Bounds>,
    group_rects: Vec<GroupRect<'a>>,
}

#[cfg(feature = "layout-shoal")]
impl<'a> ArchitectureDrawingGeometry<'a> {
    fn from_shoal(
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
            junction_bounds: Default::default(),
            group_rects,
        }
    }
}

fn architecture_cytoscape_geometry<'a>(
    layout: &ArchitectureDiagramLayout,
    model: &'a ArchitectureDiagramModel,
    node_xy: &rustc_hash::FxHashMap<&'a str, (f64, f64)>,
    settings: &ArchitectureRenderSettings,
    text_measurer: &dyn merman_render_core::text::TextMeasurer,
    mut classic_bounds: Option<&mut Option<Bounds>>,
    work_meter: &merman_render_core::resources::OperationWorkMeter,
) -> Result<ArchitectureDrawingGeometry<'a>> {
    let icon_size_px = settings.icon_size_px;
    let padding_px = settings.padding_px;
    let arch_font_size_px = settings.arch_font_size_px;
    let text_style = &settings.text_style;
    let compound_text_style = &settings.compound_text_style;

    // Mermaid Architecture uses `setupGraphViewbox()` which expands the viewBox based on the
    // SVG's `getBBox()` plus `architecture.padding`. Reconstruct that effective bbox from the
    // emitted geometry, cached Cytoscape bounds, and operation-owned text measurements.
    let classic = classic_bounds.is_some();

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
        if !classic && svc.in_group.is_none() {
            continue;
        }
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
            if let Some(bounds) = classic_bounds.as_deref_mut() {
                extend_bounds(bounds, cached.body_bounds.clone());
            }
            continue;
        }

        let svg_title_bounds = if classic
            && let Some(title) = svc
                .title
                .as_deref()
                .map(str::trim)
                .filter(|title| !title.is_empty())
        {
            let lines = wrap_svg_words_to_lines_controlled(
                title,
                icon_size_px * 1.5,
                text_measurer,
                text_style,
                work_meter,
            )?;
            svg_service_title_bounds(&lines, text_measurer, text_style)
        } else {
            None
        };
        let estimate = architecture_estimate_service_bounds(
            x,
            y,
            icon_size_px,
            arch_font_size_px,
            svc.title.as_deref(),
            text_measurer,
            compound_text_style,
            |_| svg_title_bounds.clone(),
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
        if let Some(bounds) = classic_bounds.as_deref_mut() {
            if svc.in_group.is_none() {
                extend_bounds(bounds, estimate.svg_root_bounds);
            } else {
                extend_bounds(bounds, estimate.emitted_icon_bounds);
            }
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
        if let Some(bounds) = classic_bounds.as_deref_mut() {
            extend_bounds(bounds, b);
        }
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
            if let Some(bounds) = classic_bounds.as_deref_mut() {
                extend_bounds(bounds, b.clone());
            }
        }
    }
    Ok(ArchitectureDrawingGeometry {
        junction_bounds,
        group_rects,
    })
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
    let uses_painted_viewport = native.is_some();
    #[cfg(feature = "layout-shoal")]
    let uses_painted_viewport = uses_painted_viewport || shoal_geometry.is_some();
    let mut viewport = if uses_painted_viewport {
        ArchitectureViewport::Painted(ViewportSolver::new(options.work_meter))
    } else {
        ArchitectureViewport::Classic(None)
    };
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
    #[cfg(feature = "layout-shoal")]
    let settings = if native.is_some() && shoal_geometry.is_some() {
        // Canonical layout nodes are in model occurrence order. Every service uses the same icon
        // size, chosen by the fitted layout, and junction-only diagrams retain the configured size.
        let icon_size = model
            .nodes
            .iter()
            .zip(&layout.nodes)
            .find(|(model, _)| model.node_type == ArchitectureNodeKind::Service)
            .map(|(_, node)| node.width);
        settings.with_native_shoal_layout(binding, icon_size)
    } else {
        settings
    };
    let icon_size_px = settings.icon_size_px;
    let half_icon = settings.half_icon;
    let use_max_width = settings.use_max_width;

    let a11y = architecture_a11y_nodes(
        diagram_id,
        model.acc_title.as_deref(),
        model.acc_descr.as_deref(),
    );
    checkpoints.checkpoint()?;

    let mut node_xy: rustc_hash::FxHashMap<&str, (f64, f64)> = rustc_hash::FxHashMap::default();
    if uses_painted_viewport {
        options.work_meter.charge_emit_work(layout.nodes.len())?;
    }
    for n in &layout.nodes {
        node_xy.insert(n.id.as_str(), (n.x, n.y));
    }

    let text_measurer = options.text_measurer;

    let cytoscape_geometry = |viewport: &mut ArchitectureViewport<'_>| {
        architecture_cytoscape_geometry(
            layout,
            model,
            &node_xy,
            &settings,
            text_measurer,
            viewport.classic_bounds(),
            options.work_meter,
        )
    };
    #[cfg(feature = "layout-shoal")]
    let drawing = if let Some(geometry) = shoal_geometry {
        options
            .work_meter
            .charge_emit_work(geometry.group_count())?;
        ArchitectureDrawingGeometry::from_shoal(model, geometry)
    } else {
        cytoscape_geometry(&mut viewport)?
    };
    #[cfg(not(feature = "layout-shoal"))]
    let drawing = cytoscape_geometry(&mut viewport)?;
    let ArchitectureDrawingGeometry {
        junction_bounds,
        group_rects,
    } = drawing;

    let is_empty = model.nodes.is_empty() && model.groups.is_empty() && model.edges.is_empty();
    let diagram_title = if uses_painted_viewport {
        if let Some(title) = model
            .title
            .as_deref()
            .map(str::trim)
            .filter(|title| !title.is_empty())
        {
            options.work_meter.charge_emit_work(title.len())?;
            Some(merman_render_core::entities::decode_svg_text_content_entities(title))
        } else {
            options
                .frontmatter_title
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(std::borrow::Cow::Borrowed)
        }
    } else {
        None
    };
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
    let emit_shadow_defs = settings.neo_shadow;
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
    if let ArchitectureViewport::Painted(viewport) = &mut viewport {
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
            viewport,
            &settings,
            checkpoints,
        )?;
    }
    if let ArchitectureViewport::Painted(viewport) = &mut viewport
        && let Some(native) = native
        && !matches!(native.elevation, merman_theme_contract::v2::Elevation::Flat)
    {
        use kurbo::Shape;

        let card = kurbo::Rect::new(0.0, 0.0, icon_size_px, icon_size_px);
        let silhouette = kurbo::RoundedRect::from_rect(card, native.radius).to_path(0.1);
        let silhouette_bounds = silhouette.bounding_box();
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
            viewport.include_elevation(
                silhouette_bounds + kurbo::Vec2::new(x, y),
                &native.elevation,
            )?;
            out.checkpoint()?;
        }
    }
    out.push_str(r#"<g class="architecture-edges">"#);
    out.checkpoint()?;
    // Edge bounds and DOM emission live in `architecture/edges.rs`.
    {
        #[cfg(feature = "layout-shoal")]
        let shoal_paint = shoal.map(|shoal| {
            let root =
                merman_render_core::config::ResolvedRootConfig::from_presentation(effective_config);
            ArchitectureShoalPaint {
                geometry: shoal.geometry,
                operation: shoal.operation,
                seed: root.hand_drawn_seed_or_zero(
                    merman_render_core::config::HandDrawnSeedPolicy::CompatNumber,
                ),
                hand_drawn: root.look().is_hand_drawn(),
                caption_fill: shoal_caption_fill(
                    effective_config,
                    &root,
                    native,
                    shoal.canvas_background,
                ),
            }
        });
        let mut edge_render_ctx = ArchitectureEdgeRenderContext {
            out: &mut out,
            diagram_id,
            layout,
            #[cfg(feature = "layout-shoal")]
            shoal: shoal_paint,
            model,
            node_xy: &node_xy,
            settings: &settings,
            binding,
            native,
            text_measurer,
            viewport: &mut viewport,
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
            viewport: &mut viewport,
            checkpoints,
        };
        push_architecture_services_and_junctions(&mut node_render_ctx)?;
        push_architecture_groups(&mut node_render_ctx, &group_rects, !uses_painted_viewport)?;
    }

    if let Some(title) = diagram_title
        && let ArchitectureViewport::Painted(viewport) = &mut viewport
    {
        push_architecture_diagram_title(&mut out, &title, options, &settings, native, viewport)?;
    }

    checkpoints.checkpoint()?;
    out.push_str("</svg>\n");
    out.checkpoint()?;

    let root_document = finalize_architecture_root_viewport(ArchitectureRootViewportContext {
        out: &mut out,
        root_viewport,
        root_document,
        viewport,
        work_meter: options.work_meter,
        diagram_padding_px: settings.viewport_padding_px,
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

fn push_architecture_diagram_title(
    out: &mut impl SvgOutput,
    title: &str,
    options: &ArchitectureSvgContext<'_>,
    settings: &ArchitectureRenderSettings,
    native: Option<&super::super::ArchitectureNativeStyle>,
    viewport: &mut ViewportSolver<'_>,
) -> Result<()> {
    use super::{escape_attr_into, fmt};

    const TITLE_GAP: f64 = 12.0;
    let mut style = settings.text_style.clone();
    let weight = native.map_or(700, |theme| theme.title_weight);
    style.font_weight = Some(weight.to_string());
    if let Some(theme) = native {
        style.font_family = Some(theme.title_family.clone());
    }
    let max_width = options
        .title_viewport_width
        .map(|width| width - 2.0 * settings.viewport_padding_px)
        .or_else(|| options.viewport.fit_ink_width(settings.viewport_padding_px));
    let title = MeasuredTitle::prepare(
        title,
        &style,
        max_width,
        options.text_measurer,
        options.work_meter,
    )?;
    let title_gap = if viewport.bounds().is_some() {
        TITLE_GAP
    } else {
        0.0
    };
    let [x, y] = viewport.place_title(title.extents(), title_gap)?;
    let _ = write!(
        out,
        r#"<text class="architectureDiagramTitleText" text-anchor="middle" x="{}" y="{}" font-size="{}" font-weight="{weight}""#,
        fmt(x),
        fmt(y),
        fmt(style.font_size),
    );
    title.write_text_length(out);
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
    title.write_rows(out, [x, y])?;
    out.push_str("</text>");
    out.checkpoint()
}

#[cfg(feature = "layout-shoal")]
fn shoal_caption_fill<'a>(
    config: &'a merman_model::presentation::PresentationConfig,
    root: &merman_render_core::config::ResolvedRootConfig,
    native: Option<&super::super::ArchitectureNativeStyle>,
    canvas: Option<merman_theme_contract::v2::Color>,
) -> std::borrow::Cow<'a, str> {
    use merman_theme_contract::v2::EdgeLabelBackground;
    use std::borrow::Cow;

    if root.explicit().theme_edge_label_background()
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
