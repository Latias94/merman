use super::context::ClassEmitCheckpoint;
use super::groups::ClassSplitEdgeGroupsRenderContext;
use super::nodes::{
    ClassNodesRenderContext, ClassNodesRenderState, render_class_flat_adapter_dom,
    render_class_render_tree,
};
use super::root::{CLASS_GRAPH_MARGIN_PX, ClassAccessibility, write_class_svg_document};
use super::viewbox::{ClassViewBox, ClassViewBoxContext, class_viewbox};
use super::*;
use crate::class::{ClassRenderPlan, ClassRoutePlan};
use merman_render_core::svg_output::timing::RenderTimings;

use merman_render_core::rough_svg::RoughRandomness;
#[cfg(feature = "layout-shoal")]
use merman_render_core::{
    LayoutEdge, LayoutPoint,
    route_paint::{CanonicalPaintScratch, PaintedRoute, RouteStyle},
    route_types::Marker,
};
use merman_render_core::{resources::OperationWorkMeter, svg_output::timing::RenderTiming};

#[cfg(feature = "layout-shoal")]
pub struct ClassCanonicalEdge {
    pub path: PaintedRoute,
    pub marker_points: [LayoutPoint; 4],
    pub data_points: Vec<LayoutPoint>,
    pub markers: (Marker, Marker),
}

#[cfg(feature = "layout-shoal")]
pub type ClassCanonicalPaint<'a> = dyn Fn(
        &LayoutEdge,
        kurbo::Vec2,
        f64,
        RouteStyle,
        &mut CanonicalPaintScratch,
    ) -> Result<ClassCanonicalEdge>
    + 'a;

#[cfg(feature = "layout-shoal")]
pub type ClassCanonicalRoughStroke =
    fn(&str, (Marker, Marker), &OperationWorkMeter, &RoughRandomness) -> Result<String>;

#[cfg(feature = "layout-shoal")]
pub struct ClassCanonicalRoutes<'a> {
    pub paint: &'a ClassCanonicalPaint<'a>,
    pub rough_stroke: ClassCanonicalRoughStroke,
}

#[derive(Clone, Copy)]
pub enum ClassSvgRoute<'a> {
    Prepared(&'a ClassRoutePlan),
    #[cfg(feature = "layout-shoal")]
    Canonical(&'a ClassCanonicalRoutes<'a>),
}

/// Facade-owned root, timing, random key, and selected layout route.
pub struct ClassSvgContext<'a> {
    pub diagram_id: SvgDiagramId<'a>,
    pub viewport: root_svg::RootViewportContext<'a>,
    pub work_meter: &'a OperationWorkMeter,
    pub math_renderer: Option<&'a (dyn merman_render_core::math::MathRenderer + Send + Sync)>,
    pub timing: RenderTiming,
    pub hand_drawn_seed: RoughRandomness,
    pub route: ClassSvgRoute<'a>,
}

pub fn render_class_diagram_svg_model_with_config(
    layout: &ClassDiagramLayout,
    model: &ClassSvgModel,
    plan: &ClassRenderPlan,
    mermaid_config: &merman_model::presentation::PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: ClassSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    render_class_diagram_svg_with_title_cutouts(
        layout,
        model,
        plan,
        mermaid_config,
        diagram_title,
        measurer,
        options,
        #[cfg(feature = "layout-shoal")]
        &[],
    )
}

#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn render_class_diagram_svg_with_title_cutouts(
    layout: &ClassDiagramLayout,
    model: &ClassSvgModel,
    plan: &ClassRenderPlan,
    mermaid_config: &merman_model::presentation::PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: ClassSvgContext<'_>,
    #[cfg(feature = "layout-shoal")] title_cutouts: &[kurbo::Rect],
) -> Result<root_svg::RootedSvg> {
    render_class_diagram_svg_inner(
        layout,
        model,
        plan,
        mermaid_config,
        diagram_title,
        measurer,
        options,
        #[cfg(feature = "layout-shoal")]
        title_cutouts,
        #[cfg(feature = "layout-shoal")]
        None,
    )
}

#[cfg(feature = "layout-shoal")]
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn render_class_diagram_svg_with_title_overlays(
    layout: &ClassDiagramLayout,
    model: &ClassSvgModel,
    plan: &ClassRenderPlan,
    mermaid_config: &merman_model::presentation::PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: ClassSvgContext<'_>,
    title_cutouts: &[kurbo::Rect],
    struck_group_titles: &rustc_hash::FxHashSet<String>,
) -> Result<root_svg::RootedSvg> {
    render_class_diagram_svg_inner(
        layout,
        model,
        plan,
        mermaid_config,
        diagram_title,
        measurer,
        options,
        title_cutouts,
        Some(struck_group_titles),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_class_diagram_svg_inner(
    layout: &ClassDiagramLayout,
    model: &ClassSvgModel,
    plan: &ClassRenderPlan,
    mermaid_config: &merman_model::presentation::PresentationConfig,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: ClassSvgContext<'_>,
    #[cfg(feature = "layout-shoal")] title_cutouts: &[kurbo::Rect],
    #[cfg(feature = "layout-shoal")] struck_group_titles: Option<&rustc_hash::FxHashSet<String>>,
) -> Result<root_svg::RootedSvg> {
    merman_render_core::require_rough_svg(
        &model.model().diagram_type,
        plan.render_config.look == "handDrawn" || plan.relation_theme.sketch_edges,
    )?;
    let timing = options.timing;
    let total_timer = timing.start();
    let mut timings = RenderTimings::default();
    let mut detail = ClassRenderDetails::default();
    let diagram_id = options.diagram_id;
    let emit = ClassEmitCheckpoint {
        work_meter: options.work_meter,
        #[cfg(feature = "native-compact")]
        scene: None,
    };
    let accessibility = ClassAccessibility::prepare(model, diagram_id, options.work_meter)?;
    let aria_roledescription = model.model().diagram_type.as_str();
    let mut out = BoundedSvgOutput::new(options.work_meter);
    let view_box = paint_class(
        &mut out,
        layout,
        model,
        plan,
        mermaid_config,
        diagram_title,
        measurer,
        &options,
        emit,
        accessibility.reserved_suffixes(diagram_id),
        &mut timings,
        &mut detail,
        #[cfg(feature = "layout-shoal")]
        title_cutouts,
        #[cfg(feature = "layout-shoal")]
        struck_group_titles,
    )?;
    let finalize_guard = timing.section(&mut timings.finalize_svg);
    let final_root_spec = class_root_spec(&view_box, plan);
    let mut prefix = BoundedSvgOutput::new(options.work_meter);
    #[cfg(all(feature = "layout-layered", feature = "layout-dagre"))]
    let extra_attrs: &[(&str, &str)] = if matches!(
        plan.labels.layered,
        crate::class::layered::Paint::DagreFallback
    ) {
        &[("data-layout-fallback", "dagre")]
    } else {
        &[]
    };
    #[cfg(not(all(feature = "layout-layered", feature = "layout-dagre")))]
    let extra_attrs = &[];
    let root_document = write_class_svg_document(
        &mut prefix,
        &accessibility,
        diagram_id,
        aria_roledescription,
        &options.viewport,
        final_root_spec,
        extra_attrs,
    )?;
    out.replace_range(0..0, &prefix.finish()?)?;
    out.push_str("</svg>");
    let out = out.finish()?;
    drop(finalize_guard);
    if let Some(start) = total_timer {
        timings.total = start.elapsed();
        emit_class_render_timing(&timings, &detail, layout);
    }
    root_document.complete(out)
}

pub(super) fn class_root_spec(
    view_box: &ClassViewBox<'_>,
    plan: &ClassRenderPlan,
) -> root_svg::RootViewportSpec {
    root_svg::RootViewportSpec::mermaid(
        root_svg::DiagramBounds::from_view_box(
            view_box.min_x,
            view_box.min_y,
            view_box.width,
            view_box.height,
        ),
        plan.render_config.use_max_width,
    )
    .with_max_width(root_svg::RootMaxWidth::CssSixSignificant(view_box.width))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_class<'title>(
    out: &mut impl SvgOutput,
    layout: &ClassDiagramLayout,
    model: &ClassSvgModel,
    plan: &ClassRenderPlan,
    mermaid_config: &merman_model::presentation::PresentationConfig,
    diagram_title: Option<&'title str>,
    measurer: &dyn TextMeasurer,
    options: &ClassSvgContext<'_>,
    emit: ClassEmitCheckpoint<'_>,
    reserved_suffixes: [Option<&str>; 2],
    timings: &mut RenderTimings,
    detail: &mut ClassRenderDetails,
    #[cfg(feature = "layout-shoal")] title_cutouts: &[kurbo::Rect],
    #[cfg(feature = "layout-shoal")] struck_group_titles: Option<&rustc_hash::FxHashSet<String>>,
) -> Result<ClassViewBox<'title>> {
    let ClassRenderPlan {
        labels: prepared_labels,
        relation_theme,
        typography_theme,
        node_visual_plan,
        render_config: settings,
        ..
    } = plan;
    let timing = options.timing;
    let diagram_id = options.diagram_id;
    let aria_roledescription = model.model().diagram_type.as_str();

    let build_ctx_guard = timing.section(&mut timings.build_ctx);
    #[cfg(feature = "rough-svg")]
    let hand_drawn_seed = options.hand_drawn_seed.clone();
    #[cfg(feature = "layout-shoal")]
    let canonical_routes = match options.route {
        ClassSvgRoute::Canonical(routes) => Some(routes),
        ClassSvgRoute::Prepared(_) => None,
    };
    #[cfg(feature = "layout-shoal")]
    let uses_canonical_routes = canonical_routes.is_some();
    #[cfg(not(feature = "layout-shoal"))]
    let uses_canonical_routes = false;
    let elk_parity = matches!(options.route, ClassSvgRoute::Prepared(ClassRoutePlan::Elk));
    #[cfg(feature = "layout-grid")]
    let grid = if let ClassSvgRoute::Prepared(ClassRoutePlan::Grid(settings)) = options.route {
        let mut paint = *settings;
        if !mermaid_config.explicit_config_owns_path("grid.curve")
            && matches!(relation_theme.native_edge_curve(), Some("step" | "linear"))
        {
            // The native straight/orthogonal/sketch forms can use the Grid shaft vertices.
            paint.curve = "linear";
        }
        Some(paint)
    } else {
        None
    };
    #[cfg(feature = "layout-grid")]
    let uses_grid = grid.is_some();
    #[cfg(not(feature = "layout-grid"))]
    let uses_grid = false;
    #[cfg(feature = "layout-layered")]
    let layered = if let crate::class::layered::Paint::Routed {
        routing,
        axes,
        cluster_order,
        label_y_offset,
    } = &prepared_labels.layered
    {
        use merman_render_core::svg_edge_parity::layered_route::Curve;

        let authored = mermaid_config.get_str("flowchart.curve").unwrap_or("basis");
        let curve = if !mermaid_config.explicit_config_owns_path("layered.edgeRouting")
            && let Some(native) = relation_theme.native_edge_curve()
        {
            Curve::from_mermaid(native)
        } else {
            Curve::for_edge_routing(*routing, authored)
        };
        Some(super::layered::ClassLayeredSvg {
            axes,
            cluster_order,
            curve,
            label_y_offset: *label_y_offset,
        })
    } else {
        None
    };
    #[cfg(feature = "layout-layered")]
    let uses_layered = layered.is_some();
    #[cfg(not(feature = "layout-layered"))]
    let uses_layered = false;
    #[cfg(feature = "layout-layered")]
    if let Some(layered) = layered {
        layered.validate(&layout.edges, layout.clusters.len())?;
    }
    let uses_flat_dom = elk_parity || uses_grid || uses_layered;

    // Mermaid's Dagre renderer applies fixed 8px graph margins. The flat registered renderers
    // emit the layout coordinates directly with the viewport padding as their outer margin.
    let content_tx = if uses_flat_dom || uses_canonical_routes {
        0.0
    } else {
        CLASS_GRAPH_MARGIN_PX
    };
    let content_ty = content_tx;

    // Mermaid derives the final viewport using `svg.getBBox()` (after rendering). We don't have a
    // browser DOM, so approximate the effective bbox by accumulating bounds for the elements we
    // emit (using the exact same `d` strings we output for paths).
    let mut content_bounds: Option<Bounds> = None;

    let render_guard = timing.section(&mut timings.render_svg);
    emit.checkpoint()?;

    // Mermaid emits a single `<style>` element with diagram-scoped CSS.
    if emit.writes_svg() {
        out.push_str("<style>");
        write_class_css(
            &mut merman_render_core::svg_output::XmlTextOutput::new(out),
            diagram_id.semantic_str(),
            typography_theme,
            relation_theme,
            settings.native_style.as_ref(),
        )?;
        if let Some(native) = &settings.native_style {
            super::css::write_class_native_css(
                &mut merman_render_core::svg_output::XmlTextOutput::new(out),
                diagram_id.semantic_str(),
                native,
                relation_theme,
                typography_theme.css_binding(),
            )?;
        }
        out.push_str("</style>");
        out.checkpoint()?;
    }
    emit.checkpoint()?;

    // Mermaid wraps diagram content (defs + root) in a single `<g>` element.
    if emit.writes_svg() {
        out.push_str("<g>");
        out.checkpoint()?;
    }
    // Mermaid 12 shares host markers across registered layouts.
    let used_markers =
        (uses_canonical_routes || settings.native_style.is_some()).then(std::cell::Cell::default);
    if emit.writes_svg() && used_markers.is_none() {
        class_markers(out, diagram_id, aria_roledescription, None)?;
    }
    emit.checkpoint()?;

    let ClassRenderLookups {
        class_nodes_by_id,
        class_color_indices,
        relations_by_id,
        relation_index_by_id,
        note_by_id,
        iface_by_id,
    } = ClassRenderLookups::new(model);

    drop(build_ctx_guard);

    let terminal_text_style = crate::class::class_cardinality_text_style(settings.text_style());
    let mut paint_edges = std::borrow::Cow::Borrowed(layout.edges.as_slice());
    if elk_parity {
        let edges = super::edge::class_edge_render_order(&layout.edges, &relation_index_by_id)
            .into_iter()
            .cloned()
            .collect::<Vec<_>>();
        paint_edges = std::borrow::Cow::Owned(edges);
    }
    let mut missing_section_points = rustc_hash::FxHashMap::default();
    if elk_parity {
        let nodes_by_id: rustc_hash::FxHashMap<_, _> = layout
            .nodes
            .iter()
            .map(|node| (node.id.as_str(), node))
            .collect();
        for edge in &layout.edges {
            if edge.points.is_empty()
                && let (Some(start), Some(end)) = (
                    nodes_by_id.get(edge.from.as_str()),
                    nodes_by_id.get(edge.to.as_str()),
                )
            {
                missing_section_points.insert(
                    edge.id.as_str(),
                    merman_render_core::graph_layout::elk_geometry::missing_rect_section_points(
                        start, end,
                    ),
                );
            }
        }
    }
    let line_hop_edges = if elk_parity && !relation_theme.sketch_edges {
        options.work_meter.charge(paint_edges.len())?;
        paint_edges
            .iter()
            .map(|edge| {
                let relation = relations_by_id.get(edge.id.as_str()).copied();
                let missing = missing_section_points.get(edge.id.as_str());
                merman_render_core::svg_edge_parity::line_hops::LineHopEdge {
                    id: edge.id.as_str(),
                    points: missing.map(Vec::as_slice).unwrap_or(&edge.points),
                    curve: Some(if missing.is_some() {
                        "linear"
                    } else {
                        "rounded"
                    }),
                    arrow_type_start: relation.and_then(|rel| {
                        super::edge::class_arrow_type_for_relation_end(rel.relation.type1)
                    }),
                    arrow_type_end: relation.and_then(|rel| {
                        super::edge::class_arrow_type_for_relation_end(rel.relation.type2)
                    }),
                }
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let line_hop_paths = merman_render_core::svg_edge_parity::line_hops::elk_line_hop_paths(
        mermaid_config,
        &line_hop_edges,
        options.work_meter,
    )?;
    #[cfg(feature = "layout-grid")]
    let line_hop_paths = if let Some(paint) = grid {
        crate::line_hops::line_hop_paths(
            crate::line_hops::LineHopPass::Grid {
                edges: &paint_edges,
                settings: paint,
            },
            |edge| {
                let relation = relations_by_id.get(edge.id.as_str());
                Ok(crate::line_hops::EdgeHopSpec {
                    curve: None,
                    arrow_type_start: relation.and_then(|rel| {
                        super::edge::class_arrow_type_for_relation_end(rel.relation.type1)
                    }),
                    arrow_type_end: relation.and_then(|rel| {
                        super::edge::class_arrow_type_for_relation_end(rel.relation.type2)
                    }),
                })
            },
            options.work_meter,
        )?
    } else {
        line_hop_paths
    };
    #[cfg(feature = "layout-layered")]
    let line_hop_paths = if let Some(layered) = layered {
        let style = if relation_theme.sketch_edges {
            None
        } else {
            merman_render_core::svg_edge_parity::layered_route::line_hop_style(
                mermaid_config.get_path(&["layered", "lineHops"]),
            )
        };
        crate::line_hops::line_hop_paths(
            crate::line_hops::LineHopPass::Layered {
                edges: &paint_edges,
                style,
            },
            |edge| {
                let relation = relations_by_id.get(edge.id.as_str());
                Ok(crate::line_hops::EdgeHopSpec {
                    curve: Some(layered.curve.as_str()),
                    arrow_type_start: relation.and_then(|rel| {
                        super::edge::class_arrow_type_for_relation_end(rel.relation.type1)
                    }),
                    arrow_type_end: relation.and_then(|rel| {
                        super::edge::class_arrow_type_for_relation_end(rel.relation.type2)
                    }),
                })
            },
            options.work_meter,
        )?
    } else {
        line_hop_paths
    };
    let group_ctx = ClassSplitEdgeGroupsRenderContext {
        edges: &paint_edges,
        clusters: &layout.clusters,
        native_style: settings.native_style.as_ref(),
        missing_section_points: &missing_section_points,
        work_meter: options.work_meter,
        line_hop_paths: &line_hop_paths,
        relations_by_id: &relations_by_id,
        relation_index_by_id: &relation_index_by_id,
        prepared_labels,
        #[cfg(feature = "layout-grid")]
        grid,
        #[cfg(feature = "layout-layered")]
        layered,
        #[cfg(feature = "layout-shoal")]
        canonical_routes,
        #[cfg(feature = "layout-shoal")]
        title_cutouts,
        used_markers: used_markers.as_ref(),
        diagram_marker_class: aria_roledescription,
        diagram_id,
        content_tx,
        content_ty,
        edge_use_html_labels: settings.edge_use_html_labels,
        text_measurer: measurer,
        terminal_text_style: &terminal_text_style,
        mermaid_config: Some(mermaid_config),
        math_renderer: options.math_renderer,
        look: settings.look.as_str(),
        #[cfg(feature = "rough-svg")]
        hand_drawn_seed: hand_drawn_seed.clone(),
        timing,
        uses_elk_adapter_dom: elk_parity,
        edge_paths_class: if uses_flat_dom {
            "edges edgePaths"
        } else {
            "edgePaths"
        },
        relation_theme,
        emit,
    };

    // The layout-owned render tree preserves the exact recursive Dagre graph that produced these
    // coordinates. Rendering consumes that tree directly instead of inferring namespace extraction
    // and edge ownership a second time from flattened compatibility data.
    let nodes_start = timing.start();
    let mut edge_dom_ids = Vec::new();
    if !layout.clusters.is_empty() {
        options.work_meter.charge(layout.edges.len())?;
        edge_dom_ids
            .try_reserve_exact(layout.edges.len())
            .map_err(super::namespace::class_dom_id_allocation_error)?;
        for edge in &layout.edges {
            let mut id = String::new();
            super::edge::class_edge_dom_id_into(&mut id, edge, &relation_index_by_id)?;
            edge_dom_ids.push(id);
        }
    }
    let dom_ids = super::namespace::class_dom_id_overrides(
        &layout.clusters,
        class_nodes_by_id
            .values()
            .map(|class| class.dom_id)
            .chain(note_by_id.keys().copied())
            .chain(iface_by_id.keys().copied())
            .chain(edge_dom_ids.iter().map(String::as_str)),
        reserved_suffixes,
        options.work_meter,
    )?;

    let nodes_ctx = ClassNodesRenderContext {
        layout,
        namespace_ids: &dom_ids.namespaces,
        element_ids: &dom_ids.elements,
        prepared_labels,
        prepared_svg_titles: &prepared_labels.titles_by_id,
        class_nodes_by_id: &class_nodes_by_id,
        class_color_indices: &class_color_indices,
        note_by_id: &note_by_id,
        iface_by_id: &iface_by_id,
        settings,
        #[cfg(feature = "rough-svg")]
        hand_drawn_seed: &hand_drawn_seed,
        diagram_id,
        measurer,
        mermaid_config,
        math_renderer: options.math_renderer,
        node_visual_plan,
        typography_theme,
        relation_theme,
        content_tx,
        content_ty,
        uses_canonical_routes,
        #[cfg(feature = "layout-shoal")]
        fit_width: uses_canonical_routes && options.viewport.fit_ink_width(0.0).is_some(),
        #[cfg(feature = "layout-shoal")]
        struck_group_titles,
        rough_backing: uses_canonical_routes || relation_theme.rough_backing,
        timing,
        emit,
    };
    if uses_flat_dom {
        if emit.writes_svg() {
            out.push_str(r#"<g class="root">"#);
        }
        render_class_flat_adapter_dom(
            ClassNodesRenderState {
                out,
                content_bounds: &mut content_bounds,
                detail,
            },
            &nodes_ctx,
            &group_ctx,
        )?;
        if emit.writes_svg() {
            out.push_str("</g>"); // root
            out.push_str("</g>"); // wrapper
        }
    } else {
        if emit.writes_svg() {
            out.push_str(r#"<g class="root">"#);
            out.checkpoint()?;
        }
        render_class_render_tree(
            ClassNodesRenderState {
                out,
                content_bounds: &mut content_bounds,
                detail,
            },
            &nodes_ctx,
            &group_ctx,
        )?;
        if emit.writes_svg() {
            out.push_str("</g>"); // root
            out.push_str("</g>"); // wrapper
            out.checkpoint()?;
        }
    }
    if let Some(s) = nodes_start {
        detail.nodes += s.elapsed();
    }
    if emit.writes_svg()
        && let Some(used) = &used_markers
    {
        class_markers(out, diagram_id, aria_roledescription, Some(used.get()))?;
    }

    // Mermaid 12 renderers append shared resources after the graph wrapper. ELK changes
    // only the layout geometry and edge z-order; it does not create a second top-level painter.
    if emit.writes_svg() {
        typography_theme
            .css_binding()
            .look_defs
            .write_shadow_defs(out, diagram_id)?;
        typography_theme
            .css_binding()
            .look_defs
            .write_gradient(out, diagram_id)?;
    }
    emit.checkpoint()?;

    drop(render_guard);
    let viewbox_guard = timing.section(&mut timings.viewbox);

    #[cfg(feature = "native-compact")]
    if let Some(scene) = emit.scene() {
        scene.include_depth_bounds(&mut content_bounds);
    }
    let view_box = class_viewbox(ClassViewBoxContext {
        content_bounds,
        viewport_padding: settings.viewport_padding,
        diagram_title,
        diagram_title_bbox_x: diagram_title
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(|title| {
                if let Some(native) = &settings.native_style {
                    return measurer.measure_svg_title_bbox_x(title, &native.title_style);
                }
                let title_style = TextStyle {
                    font_family: settings.text_style().font_family.clone(),
                    // Mermaid emits `classDiagramTitleText`, while the Class stylesheet's 18px
                    // rule targets `classTitleText`; the diagram title therefore inherits the
                    // root SVG font size.
                    font_size: settings.text_style().font_size,
                    font_weight: None,
                    font_style: None,
                };
                measurer.measure_svg_title_bbox_x(title, &title_style)
            }),
    });

    // Mermaid renders the diagram title as a direct child of `<svg>` (outside the wrapper `<g>`),
    // centered in the root viewport.
    if emit.writes_svg()
        && let Some(title) = view_box.title.as_ref()
    {
        super::label::write_class_diagram_title(out, title.x, title.y, title.text);
        out.checkpoint()?;
    }

    drop(viewbox_guard);
    Ok(view_box)
}
