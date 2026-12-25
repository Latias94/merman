use super::structure::{StateRootBuckets, StateRootContents, bucket_roots};
use super::*;
use crate::state::{
    StateContainment,
    containment::{allocation_failed, buffer},
};
use merman_model::OperationPhase;
#[cfg(any(feature = "rough-svg", all(test, feature = "layout-shoal")))]
use merman_render_core::rough_svg::RoughRandomness;
#[cfg(feature = "layout-shoal")]
use merman_render_core::svg_output::cutout::{self, CaptionCutouts};
use merman_render_core::{
    config::{ConfigLookup, config_bool},
    number_format::canonicalize_number,
    svg_bounds::svg_path_bounds_from_d,
    svg_edge_parity::line_hops::{LineHopEdge, elk_line_hop_paths},
    svg_output::XmlTextOutput,
    svg_scan::{SvgTagScanner, end_tag_name, extract_exact_quoted_attr, start_tag_name},
    text::{svg_text_vertical_extents_px, svg_title_bbox_vertical_extents_px},
    theme_svg::viewport::{MeasuredTitle, TitleExtents},
};
#[cfg(feature = "rough-svg")]
use roughr::core::{RoughJsSeed, RoughMathRandom};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StateRenderPass {
    Complete,
    Depth,
    Foreground,
}

#[derive(Default)]
pub(super) struct FlatElkBounds {
    bounds: Option<Bounds>,
    translations: Vec<(f64, f64)>,
}

impl FlatElkBounds {
    fn include(&mut self, mut bounds: Bounds, translation: (f64, f64)) {
        for &(x, y) in std::iter::once(&translation).chain(self.translations.iter().rev()) {
            bounds.min_x += x;
            bounds.max_x += x;
            bounds.min_y += y;
            bounds.max_y += y;
        }
        if ![bounds.min_x, bounds.min_y, bounds.max_x, bounds.max_y]
            .into_iter()
            .all(f64::is_finite)
            || (bounds.max_x - bounds.min_x < 1e-9 && bounds.max_y - bounds.min_y < 1e-9)
        {
            return;
        }
        if let Some(current) = &mut self.bounds {
            current.min_x = current.min_x.min(bounds.min_x);
            current.min_y = current.min_y.min(bounds.min_y);
            current.max_x = current.max_x.max(bounds.max_x);
            current.max_y = current.max_y.max(bounds.max_y);
        } else {
            self.bounds = Some(bounds);
        }
    }

    fn include_fragment(&mut self, fragment: &str) -> Option<()> {
        fn number(raw: &str) -> Option<f64> {
            raw.trim()
                .trim_end_matches("px")
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite())
        }

        let mut scanner = SvgTagScanner::new(fragment);
        while let Some(tag) = scanner.next_tag() {
            let raw = tag.raw();
            if let Some(name) = end_tag_name(raw) {
                if matches!(name, "g" | "a") {
                    self.translations.pop()?;
                }
                continue;
            }
            let name = start_tag_name(raw)?;
            let attr = |key| extract_exact_quoted_attr(raw, key);
            let coord = |key| attr(key).and_then(number).unwrap_or(0.0);
            let translation = if let Some(transform) = attr("transform") {
                let (x, y) = transform
                    .strip_prefix("translate(")?
                    .strip_suffix(')')?
                    .split_once(',')?;
                (number(x)?, number(y)?)
            } else {
                (0.0, 0.0)
            };
            let (x0, y0, x1, y1) = match name {
                "g" | "a" => {
                    if !tag.is_self_closing() {
                        self.translations.push(translation);
                    }
                    continue;
                }
                "rect" | "foreignObject" => {
                    if name == "foreignObject" {
                        scanner
                            .matching_end_with_checkpoints(tag, &mut || {
                                Ok::<(), std::convert::Infallible>(())
                            })
                            .ok()??;
                    }
                    let (x, y) = (coord("x"), coord("y"));
                    (x, y, x + coord("width"), y + coord("height"))
                }
                "circle" => {
                    let (x, y, radius) = (coord("cx"), coord("cy"), coord("r"));
                    (x - radius, y - radius, x + radius, y + radius)
                }
                "line" => (coord("x1"), coord("y1"), coord("x2"), coord("y2")),
                "path" => {
                    let Some(path) = attr("d").and_then(svg_path_bounds_from_d) else {
                        continue;
                    };
                    (path.min_x, path.min_y, path.max_x, path.max_y)
                }
                "text" | "tspan" => continue,
                _ => return None,
            };
            if ![x0, y0, x1, y1].into_iter().all(f64::is_finite) {
                continue;
            }
            self.include(
                Bounds {
                    min_x: x0.min(x1),
                    min_y: y0.min(y1),
                    max_x: x0.max(x1),
                    max_y: y0.max(y1),
                },
                translation,
            );
        }
        (self.translations.is_empty() && scanner.cursor() == fragment.len()).then_some(())
    }

    fn finish(self) -> Option<Bounds> {
        self.bounds.filter(|bounds| {
            (bounds.max_x - bounds.min_x).is_finite() && (bounds.max_y - bounds.min_y).is_finite()
        })
    }
}

fn include_elk_fragment(
    bounds: &mut Option<FlatElkBounds>,
    out: &impl SvgOutput,
    start: usize,
    viewport: &mut StateViewport<'_>,
) -> Result<()> {
    if let Some(geometry) = bounds {
        let fragment = &out.as_str()[start..];
        viewport.charge_classic_fragment_scan(fragment.len())?;
        if geometry.include_fragment(fragment).is_none() {
            *bounds = None;
        }
    }
    Ok(())
}

pub(super) fn state_render_passes(ctx: &StateRenderCtx<'_>) -> &'static [StateRenderPass] {
    if ctx.has_node_shadows {
        &[StateRenderPass::Depth, StateRenderPass::Foreground]
    } else {
        &[StateRenderPass::Complete]
    }
}
#[cfg(feature = "layout-shoal")]
fn prepare_state_caption_cutouts(
    ctx: &StateRenderCtx<'_>,
    title_cutouts: &[kurbo::Rect],
) -> Result<Option<CaptionCutouts>> {
    use merman_theme_contract::v2::EdgeLabelBackground;

    let theme = ctx.style_plan.compatibility();
    let paint = theme.native_edge_label_paint;
    let plate = paint.and_then(|paint| paint.automatic_caption);
    let cutout_labels = match paint {
        Some(paint) => match paint.mode {
            EdgeLabelBackground::Auto => paint.canvas.channels()[3] < u8::MAX,
            EdgeLabelBackground::Canvas => paint.canvas.channels()[3] == 0,
            EdgeLabelBackground::Pill => paint.node.channels()[3] == 0,
            EdgeLabelBackground::Transparent => true,
        },
        None => cutout::is_transparent_paint(if ctx.html_labels {
            &theme.edge_label_background
        } else {
            &theme.label_background
        }),
    };
    if plate.is_none() && !cutout_labels {
        return if title_cutouts.is_empty() {
            Ok(None)
        } else {
            CaptionCutouts::new(title_cutouts.iter().copied(), ctx.work_meter).map(Some)
        };
    }

    // Auto may leave a label unbacked when the sampled composite surface is translucent.
    let sampled_paint =
        paint.filter(|paint| plate.is_none() && paint.mode == EdgeLabelBackground::Auto);
    ctx.work_meter.charge_emit_work(ctx.edges.len())?;
    let mut envelopes = Vec::new();
    for edge in ctx.edges {
        if edge.label.trim().is_empty()
            || state_is_hidden(ctx, &edge.start)
            || state_is_hidden(ctx, &edge.end)
            || state_is_hidden(ctx, &edge.id)
            || state_is_shadowed_self_loop_edge(ctx, edge)
        {
            continue;
        }
        let Some(label) = ctx
            .layout_edges_by_id
            .get(edge.id.as_str())
            .and_then(|edge| edge.label.as_ref())
        else {
            continue;
        };
        let bounds = kurbo::Rect::from_center_size((label.x, label.y), (label.width, label.height));
        if let Some(paint) = sampled_paint
            && state_edge_label_fill(ctx, paint, bounds.center())?.channels()[3] == u8::MAX
        {
            continue;
        }
        envelopes.push(plate.map_or(bounds, |plate| plate.footprint(bounds)));
    }
    CaptionCutouts::new(
        title_cutouts.iter().copied().chain(envelopes),
        ctx.work_meter,
    )
    .map(Some)
}

#[cfg(all(test, feature = "layout-shoal"))]
mod tests {
    use super::*;
    use kurbo::{BezPath, Point, Shape, Vec2};
    use merman_model::{
        family::DiagramFamilyId, presentation::PresentationConfig, runtime::RuntimePolicy,
    };
    use merman_render_core::{
        layout_backend::GraphLayoutBackend, resources::RenderResourcePolicy, route_types::Marker,
        text::DeterministicTextMeasurer,
    };
    use serde_json::json;

    #[test]
    fn flat_elk_fragments_match_the_compatibility_scan() {
        let fragments = [
            r#"<g transform="translate(10000000000000000, 1)"><g transform="translate(-10000000000000000, 2)"><rect x="0.25" y="-1" width="1" height="12"/></g></g>"#,
            r#"<g><path d="M 20 25 C 50 0 70 70 90 5"/><circle r="7"/></g>"#,
            r#"<g transform="translate(20, 16)"><foreignObject width="10" height="9"><svg><rect width="1000" height="1000"/></svg></foreignObject></g>"#,
            r#"<g><text><tspan>Text &amp; caption</tspan></text></g>"#,
        ];
        let mut bounds = FlatElkBounds::default();
        for fragment in fragments {
            bounds.include_fragment(fragment).unwrap();
        }
        let expected =
            merman_render_core::svg_bounds::svg_emitted_bounds_from_svg(&fragments.concat());
        assert_eq!(bounds.finish(), expected);
        assert!(
            FlatElkBounds::default()
                .include_fragment(r#"<g transform="rotate(45)"><rect width="1" height="1"/></g>"#)
                .is_none()
        );
    }

    fn render_canonical_state_without_edges(
        layout: &StateDiagramLayout,
        model: &StateSvgModel,
        styles: &crate::state::StateStylePlan,
        meter: &OperationWorkMeter,
    ) -> Result<root_svg::RootedSvg> {
        fn unexpected_edge<'points>(
            _: &LayoutEdge,
            _: Vec2,
            _: f64,
            _: Option<&RoughRandomness>,
            _: &'points mut CanonicalPaintScratch,
        ) -> Result<StateCanonicalEdge<'points>> {
            unreachable!("fixture has no edges")
        }

        let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
        let diagram_id = SvgDiagramId::new("state-containment-test").unwrap();
        render_state_diagram_svg_model(
            layout,
            model,
            &Default::default(),
            styles,
            &json!({"look": "classic", "htmlLabels": false}),
            None,
            &DeterministicTextMeasurer::default(),
            &StateSvgContext {
                diagram_id,
                viewport: root_svg::RootViewportContext::new(DiagramFamilyId::STATE, diagram_id),
                route: StateSvgRoute::Canonical(&unexpected_edge),
                work_meter: meter,
                operation: &operation,
                render_seed: 1,
                timing: timing::RenderTiming::disabled(),
                include_edges: false,
                include_nodes: true,
                native_theme: None,
            },
        )
    }

    #[test]
    fn state_svg_requires_the_exact_prepared_model_node_id_sequence() {
        let model = StateSvgModel {
            nodes: serde_json::from_value(json!([
                {"id":"A", "shape":"roundedWithTitle", "isGroup":true},
                {"id":"B", "shape":"rect", "parentId":"A"}
            ]))
            .unwrap(),
            ..Default::default()
        };
        let policy = RenderResourcePolicy::constrained();
        let styles = crate::state::StateStylePlan::resolve_for_layout(
            &model,
            &PresentationConfig::default(),
            GraphLayoutBackend::Shoal,
            None,
            None,
            Some(&OperationWorkMeter::new(policy)),
        )
        .unwrap();
        let layout =
            serde_json::from_value(json!({"nodes": [], "clusters": [], "edges": []})).unwrap();
        assert!(
            render_canonical_state_without_edges(
                &layout,
                &model.clone(),
                &styles,
                &OperationWorkMeter::new(policy),
            )
            .is_ok()
        );

        let mut shorter = model.clone();
        shorter.nodes.remove(0);
        let mut longer = model.clone();
        let mut extra = model.nodes[1].clone();
        extra.id = "C".to_owned();
        longer.nodes.push(extra);
        let mut reordered = model.clone();
        reordered.nodes.swap(0, 1);
        let mut replaced = model.clone();
        replaced.nodes[1].id = "C".to_owned();
        for wrong_model in [shorter, longer, reordered, replaced] {
            let result = render_canonical_state_without_edges(
                &layout,
                &wrong_model,
                &styles,
                &OperationWorkMeter::new(policy),
            );
            assert!(matches!(
                result,
                Err(merman_render_core::Error::InvalidModel { message })
                    if message.contains("SVG model node ID sequence")
            ));
        }
    }

    #[test]
    fn state_native_composite_paint_does_not_walk_each_ancestor_chain() {
        const GROUPS: usize = 384;
        fn render_work(nested: bool) -> usize {
            let model = StateSvgModel {
                nodes: (0..GROUPS)
                    .rev()
                    .map(|slot| {
                        serde_json::from_value(json!({
                            "id": format!("G{slot:03}"),
                            "shape": "roundedWithTitle",
                            "isGroup": true,
                            "parentId": slot.checked_sub(1)
                                .filter(|_| nested)
                                .map(|parent| format!("G{parent:03}")),
                        }))
                        .unwrap()
                    })
                    .collect(),
                ..Default::default()
            };
            let clusters = model
                .nodes
                .iter()
                .map(|node| {
                    json!({
                        "id": node.id, "x": 80, "y": 80, "width": 160, "height": 160,
                        "diff": 0, "offset_y": 0, "title": node.id,
                        "title_label": {"x": 80, "y": 12, "width": 40, "height": 16},
                        "effective_dir": "TB", "padding": 8,
                        "title_margin_top": 0, "title_margin_bottom": 0,
                    })
                })
                .collect::<Vec<_>>();
            let layout =
                serde_json::from_value(json!({"nodes": [], "clusters": clusters, "edges": []}))
                    .unwrap();
            let config = json!({"look": "classic", "htmlLabels": false});
            let styles = crate::state::StateStylePlan::resolve_classic(&model, &config, false);
            let meter =
                OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
            render_canonical_state_without_edges(&layout, &model, &styles, &meter).unwrap();
            meter.used()
        }

        let flat = render_work(false);
        let deep = render_work(true);
        assert!(
            deep <= flat + 64 * GROUPS,
            "flat {flat}, deeply nested {deep} emit work units"
        );
    }

    #[test]
    fn state_classic_caption_paint_controls_foreign_cutouts_and_keeps_the_terminal() {
        fn paint_edge<'a>(
            edge: &LayoutEdge,
            _: Vec2,
            _: f64,
            _: Option<&RoughRandomness>,
            _: &'a mut CanonicalPaintScratch,
        ) -> Result<StateCanonicalEdge<'a>> {
            let [start, end] = edge.points.as_slice() else {
                panic!("expected a straight test route");
            };
            Ok(StateCanonicalEdge {
                d: format!("M{} {}L{} {}", start.x, start.y, end.x, end.y),
                bounds: Bounds {
                    min_x: start.x,
                    min_y: start.y,
                    max_x: end.x,
                    max_y: end.y,
                },
                data_points: &[],
                marker_points: [start.clone(), start.clone(), start.clone(), end.clone()],
                end_marker: Marker {
                    depth: 8.0,
                    width: 8.0,
                    trim: 0.0,
                },
                rough_d: None,
            })
        }

        let layout: StateDiagramLayout = serde_json::from_value(json!({
            "nodes": [], "clusters": [], "edges": [
                {"id":"crossing","from":"A","to":"B","points":[{"x":0,"y":20},{"x":100,"y":20}]},
                {"id":"middle","from":"C","to":"D","points":[{"x":30,"y":0},{"x":30,"y":40}],
                 "label":{"x":30,"y":20,"width":18,"height":12}},
                {"id":"near-tip","from":"E","to":"F","points":[{"x":94,"y":0},{"x":94,"y":40}],
                 "label":{"x":94,"y":20,"width":8,"height":12}}
            ]
        }))
        .unwrap();
        let model = StateSvgModel {
            edges: layout
                .edges
                .iter()
                .map(|edge| StateSvgEdge {
                    id: edge.id.clone(),
                    start: edge.from.clone(),
                    end: edge.to.clone(),
                    label: if edge.label.is_some() {
                        edge.id.clone()
                    } else {
                        String::new()
                    },
                    arrow_type_end: "arrow_barb".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
        let diagram_id = SvgDiagramId::new("state-caption-test").unwrap();
        let measurer = DeterministicTextMeasurer::default();
        for html in [false, true] {
            let title = kurbo::Rect::new(58.0, 15.0, 69.0, 25.0);
            for (html_paint, svg_paint, title_windows, clear_in_html) in [
                ("none", "#ffffff", [].as_slice(), Some(true)),
                ("#ffffff", "rgba(10, 20, 30, 0)", [].as_slice(), Some(false)),
                ("#ffffff", "#ffffff", std::slice::from_ref(&title), None),
            ] {
                let config = json!({"look":"classic", "htmlLabels":html, "themeVariables":{
                    "edgeLabelBackground":html_paint, "labelBackgroundColor":svg_paint
                }});
                let style = crate::state::StateStylePlan::resolve_classic(&model, &config, false);
                let work = OperationWorkMeter::new(RenderResourcePolicy::constrained());
                let svg = render_state_diagram_svg_model_with_title_cutouts(
                    &layout,
                    &model,
                    &Default::default(),
                    &style,
                    &config,
                    None,
                    &measurer,
                    &StateSvgContext {
                        diagram_id,
                        viewport: root_svg::RootViewportContext::new(
                            DiagramFamilyId::STATE,
                            diagram_id,
                        ),
                        route: StateSvgRoute::Canonical(&paint_edge),
                        work_meter: &work,
                        operation: &operation,
                        render_seed: 1,
                        timing: timing::RenderTiming::disabled(),
                        include_edges: true,
                        include_nodes: false,
                        native_theme: None,
                    },
                    title_windows,
                )
                .unwrap()
                .into_string_for(DiagramFamilyId::STATE)
                .unwrap();
                let document = roxmltree::Document::parse(&svg).unwrap();
                let shaft = document
                    .descendants()
                    .find(|node| {
                        node.attribute("data-id") == Some("crossing") && node.has_tag_name("path")
                    })
                    .unwrap();
                let clip = shaft.attribute("clip-path");
                if clear_in_html.is_none_or(|clear| html == clear) {
                    let id = clip
                        .unwrap()
                        .strip_prefix("url(#")
                        .unwrap()
                        .strip_suffix(')')
                        .unwrap();
                    let shape = document
                        .descendants()
                        .find(|node| node.attribute("id") == Some(id))
                        .unwrap()
                        .first_element_child()
                        .unwrap();
                    let clip = BezPath::from_svg(shape.attribute("d").unwrap()).unwrap();
                    let holes: &[Point] = if clear_in_html.is_some() {
                        &[Point::new(30.0, 20.0), Point::new(94.0, 20.0)]
                    } else {
                        &[Point::new(63.0, 20.0)]
                    };
                    for &point in holes {
                        assert_eq!(clip.winding(point) % 2, 0);
                    }
                    assert_ne!(clip.winding(Point::new(100.0, 20.0)) % 2, 0);
                    if clear_in_html.is_none() {
                        assert!(shaft.attribute("marker-end").is_some());
                        assert_ne!(clip.winding(Point::new(30.0, 20.0)) % 2, 0);
                        continue;
                    }
                    assert!(shaft.attribute("marker-end").is_none());
                    let marker = shaft.next_sibling_element().unwrap();
                    assert_eq!(marker.attribute("aria-hidden"), Some("true"));
                    assert_eq!(marker.attribute("d"), shaft.attribute("d"));
                    assert!(marker.attribute("marker-end").is_some());
                    assert!(marker.attribute("clip-path").is_none());
                } else {
                    assert!(clip.is_none());
                    assert!(shaft.attribute("marker-end").is_some());
                }
            }
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "The SVG writer takes layout, route geometry, and resolved styles separately."
)]
pub fn render_state_diagram_svg_model(
    layout: &StateDiagramLayout,
    model: &StateSvgModel,
    label_sidecar: &crate::state::StateLabelSidecar,
    style_plan: &crate::state::StateStylePlan,
    effective_config: &dyn ConfigLookup,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &StateSvgContext<'_>,
) -> Result<root_svg::RootedSvg> {
    render_state_diagram_svg_model_with_title_cutouts(
        layout,
        model,
        label_sidecar,
        style_plan,
        effective_config,
        diagram_title,
        measurer,
        options,
        #[cfg(feature = "layout-shoal")]
        &[],
    )
}

pub(super) fn state_diagram_title(title: Option<&str>) -> Option<&str> {
    title.map(str::trim).filter(|title| !title.is_empty())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_state_paint<'a>(
    layout: &'a StateDiagramLayout,
    model: &'a StateSvgModel,
    label_sidecar: &'a crate::state::StateLabelSidecar,
    svg_style_plan: &'a crate::state::StateStylePlan,
    effective_config: &dyn ConfigLookup,
    measurer: &'a dyn TextMeasurer,
    options: &StateSvgContext<'a>,
    #[cfg(feature = "layout-shoal")] title_cutouts: &[kurbo::Rect],
) -> Result<(StateRenderCtx<'a>, StateRootBuckets<'a>)> {
    options.work_meter.checkpoint(OperationPhase::Emit)?;
    let style_plan = svg_style_plan;
    let compatibility = style_plan.compatibility();
    crate::require_rough_svg(
        "stateDiagram",
        compatibility.is_hand_drawn()
            || compatibility.native_edge_style()
                == Some(merman_theme_contract::v2::EdgeStyle::Sketch),
    )?;
    let elk_parity = options.route.elk_parity();
    #[cfg(feature = "layout-shoal")]
    let canonical_routes = options.route.canonical_routes();
    let diagram_id = options.diagram_id;
    let fallback;
    let containment = if let Some(containment) = style_plan.containment() {
        containment.validate_svg_model(model, options.work_meter)?;
        containment
    } else {
        #[cfg(feature = "layout-shoal")]
        let wrap_notes = canonical_routes.is_some();
        #[cfg(not(feature = "layout-shoal"))]
        let wrap_notes = false;
        fallback =
            StateContainment::build(model, wrap_notes, options.work_meter, OperationPhase::Emit)?;
        &fallback
    };

    let state_render_settings = crate::state::StateConfigView::new(effective_config)
        .render_settings(style_plan.compatibility());
    let serialized_diagram_look = style_plan.compatibility().serialized_look.clone();
    #[cfg(feature = "rough-svg")]
    let resolved_seed = if state_render_settings.hand_drawn_seed == 0.0 {
        options.render_seed as f64
    } else {
        state_render_settings.hand_drawn_seed
    };
    #[cfg(feature = "rough-svg")]
    let hand_drawn_seed = RoughRandomness::new(
        RoughJsSeed::new(resolved_seed),
        RoughMathRandom::new(options.operation.derive_u64("render.state.roughjs", 0)),
    );
    #[cfg(all(not(feature = "rough-svg"), feature = "layout-shoal"))]
    let hand_drawn_seed = merman_render_core::rough_svg::operation_randomness(
        options.operation,
        state_render_settings.hand_drawn_seed,
        "render.state.roughjs",
    );
    #[cfg(feature = "rough-svg")]
    let rough_cache = StateRoughCache::default();

    fn map<K: Eq + std::hash::Hash, V>(capacity: usize) -> Result<FxHashMap<K, V>> {
        let mut rows = FxHashMap::default();
        rows.try_reserve(capacity)
            .map_err(|_| allocation_failed())?;
        Ok(rows)
    }
    let mut nodes_by_id = map(model.nodes.len())?;
    let mut parent = map(model.nodes.len())?;
    for (slot, n) in model.nodes.iter().enumerate() {
        options.work_meter.charge_emit_work(n.id.len().max(1))?;
        nodes_by_id.insert(n.id.as_str(), n);
        if let Some(container) = containment.parent(model, slot) {
            parent.insert(n.id.as_str(), container);
        }
    }

    let mut layout_nodes_by_id = map(layout.nodes.len())?;
    for n in &layout.nodes {
        options.work_meter.charge_emit_work(n.id.len().max(1))?;
        layout_nodes_by_id.insert(n.id.as_str(), n);
    }

    let mut layout_edges_by_id = map(layout.edges.len())?;
    for e in &layout.edges {
        options.work_meter.charge_emit_work(e.id.len().max(1))?;
        layout_edges_by_id.insert(e.id.as_str(), e);
    }

    let mut layout_clusters_by_id = map(layout.clusters.len())?;
    for c in &layout.clusters {
        options.work_meter.charge_emit_work(c.id.len().max(1))?;
        layout_clusters_by_id.insert(c.id.as_str(), c);
    }

    // Mermaid's state diagram DOM insertion order follows the order of `StateDB.getData().nodes`
    // (see `dataFetcher.ts` + dagre renderer `graph.nodes()` iteration). Our semantic model's
    // `nodes` already preserves that first-seen insertion order, so use it directly.
    #[cfg(feature = "layout-layered")]
    let layered_paint = options.route.layered();
    #[cfg(feature = "layout-layered")]
    let layered_routes = layered_paint.and_then(|paint| paint.routes.as_ref());
    #[cfg(not(feature = "layout-layered"))]
    let uses_layered = false;
    #[cfg(feature = "layout-layered")]
    let uses_layered = layered_routes.is_some();
    #[cfg(not(feature = "layout-grid"))]
    let uses_grid = false;
    #[cfg(feature = "layout-grid")]
    let grid_paint = options.route.grid();
    #[cfg(feature = "layout-grid")]
    let uses_grid = grid_paint.is_some();
    let mut node_order = buffer(if uses_layered {
        layout
            .nodes
            .len()
            .checked_add(layout.clusters.len())
            .ok_or_else(allocation_failed)?
    } else if uses_grid {
        layout.nodes.len()
    } else {
        model.nodes.len()
    })?;
    if uses_layered {
        node_order.extend(
            layout.clusters.iter().map(|group| group.id.as_str()).chain(
                layout
                    .nodes
                    .iter()
                    .filter(|node| !node.is_cluster)
                    .map(|node| node.id.as_str()),
            ),
        );
    } else if uses_grid {
        // Grid keeps the StateDB order, including merged note-group slots.
        node_order.extend(layout.nodes.iter().map(|n| n.id.as_str()));
    } else {
        node_order.extend(model.nodes.iter().map(|n| n.id.as_str()));
    }

    let native = options.native_theme;
    let native_elevation = native
        .map(|theme| &theme.elevation)
        .filter(|elevation| **elevation != merman_theme_contract::v2::Elevation::Flat);
    let mut ctx = StateRenderCtx {
        work_meter: options.work_meter,
        diagram_id,
        uses_elk_adapter_dom: elk_parity,
        elk_edge_paths: &layout.elk_edge_paths,
        elk_line_hop_paths: FxHashMap::default(),
        #[cfg(feature = "layout-grid")]
        grid_edges: None,
        #[cfg(feature = "layout-layered")]
        layered_edges: None,
        diagram_look: state_render_settings.diagram_look,
        serialized_diagram_look,
        palette_size: style_plan.compatibility().redux_palette.len(),
        #[cfg(any(feature = "rough-svg", feature = "layout-shoal"))]
        hand_drawn_seed,
        html_labels: state_render_settings.html_labels,
        html_label_wrapping_width: state_render_settings.html_label_wrapping_width,
        label_min_width: state_render_settings.label_min_width,
        state_padding: state_render_settings.state_padding,
        node_order,
        nodes_by_id,
        layout_nodes_by_id,
        layout_edges_by_id,
        layout_clusters_by_id,
        composite_paints: Default::default(),
        #[cfg(feature = "layout-shoal")]
        transition_surfaces: None,
        #[cfg(feature = "layout-shoal")]
        canonical_routes,
        #[cfg(feature = "layout-shoal")]
        caption_cutouts: None,
        #[cfg(feature = "layout-shoal")]
        struck_group_titles: None,
        parent,
        security_level_loose: state_render_settings.security_level_loose,
        navigation_security: state_render_settings.navigation_security,
        links: &model.links,
        states: &model.states,
        edges: &model.edges,
        include_edges: options.include_edges,
        include_nodes: options.include_nodes,
        native_theme: native.is_some(),
        has_node_shadows: options.include_nodes && native_elevation.is_some(),
        native_elevation,
        measurer,
        label_sidecar,
        style_plan: svg_style_plan,
        #[cfg(feature = "rough-svg")]
        rough_cache,
    };

    #[cfg(feature = "layout-grid")]
    if let Some(settings) = grid_paint {
        ctx.grid_edges = Some(grid::prepare_edges(&ctx, settings)?);
    }
    #[cfg(feature = "layout-layered")]
    if let Some(routes) = layered_routes {
        ctx.layered_edges = Some(layered::prepare_edges(
            &ctx,
            layout,
            routes,
            effective_config,
        )?);
    }
    if elk_parity {
        ctx.elk_line_hop_paths = prepare_state_line_hop_paths(&ctx, effective_config)?;
    }
    let roots = bucket_roots(&ctx)?;
    if ctx.uses_native_paint() {
        ctx.composite_paints = composite_paint::prepare_composite_paints(&ctx, containment)?;
        ctx.work_meter.checkpoint(OperationPhase::Emit)?;
    }
    #[cfg(feature = "layout-shoal")]
    if ctx.uses_canonical_routes() && ctx.include_edges {
        ctx.caption_cutouts = prepare_state_caption_cutouts(&ctx, title_cutouts)?;
        ctx.transition_surfaces = composite_paint::prepare_transition_surfaces(&ctx)?;
    }

    Ok((ctx, roots))
}

#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub fn render_state_diagram_svg_model_with_title_cutouts(
    layout: &StateDiagramLayout,
    model: &StateSvgModel,
    label_sidecar: &crate::state::StateLabelSidecar,
    style_plan: &crate::state::StateStylePlan,
    effective_config: &dyn ConfigLookup,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &StateSvgContext<'_>,
    #[cfg(feature = "layout-shoal")] title_cutouts: &[kurbo::Rect],
) -> Result<root_svg::RootedSvg> {
    render_state_diagram_svg_model_inner(
        layout,
        model,
        label_sidecar,
        style_plan,
        effective_config,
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
pub fn render_state_diagram_svg_model_with_title_overlays(
    layout: &StateDiagramLayout,
    model: &StateSvgModel,
    label_sidecar: &crate::state::StateLabelSidecar,
    style_plan: &crate::state::StateStylePlan,
    effective_config: &dyn ConfigLookup,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &StateSvgContext<'_>,
    title_cutouts: &[kurbo::Rect],
    struck_group_titles: &rustc_hash::FxHashSet<String>,
) -> Result<root_svg::RootedSvg> {
    render_state_diagram_svg_model_inner(
        layout,
        model,
        label_sidecar,
        style_plan,
        effective_config,
        diagram_title,
        measurer,
        options,
        title_cutouts,
        Some(struck_group_titles),
    )
}

#[allow(clippy::too_many_arguments)]
fn render_state_diagram_svg_model_inner(
    layout: &StateDiagramLayout,
    model: &StateSvgModel,
    label_sidecar: &crate::state::StateLabelSidecar,
    style_plan: &crate::state::StateStylePlan,
    effective_config: &dyn ConfigLookup,
    diagram_title: Option<&str>,
    measurer: &dyn TextMeasurer,
    options: &StateSvgContext<'_>,
    #[cfg(feature = "layout-shoal")] title_cutouts: &[kurbo::Rect],
    #[cfg(feature = "layout-shoal")] struck_group_titles: Option<&rustc_hash::FxHashSet<String>>,
) -> Result<root_svg::RootedSvg> {
    let timing = options.timing;
    let mut timings = super::timing::RenderTimings::default();
    let total_timer = timing.start();
    let diagram_id = options.diagram_id;
    let _g_build_ctx = timing.section(&mut timings.build_ctx);
    let svg_style_plan = style_plan.for_svg();
    #[cfg_attr(not(feature = "layout-shoal"), allow(unused_mut))]
    let (mut ctx, roots) = prepare_state_paint(
        layout,
        model,
        label_sidecar,
        &svg_style_plan,
        effective_config,
        measurer,
        options,
        #[cfg(feature = "layout-shoal")]
        title_cutouts,
    )?;
    #[cfg(feature = "layout-shoal")]
    {
        ctx.struck_group_titles = struck_group_titles;
    }
    let ctx = ctx;
    drop(_g_build_ctx);
    let state_render_settings = crate::state::StateConfigView::new(effective_config)
        .render_settings(style_plan.compatibility());
    let title_top_margin = state_render_settings.title_top_margin;
    let diagram_title = state_diagram_title(diagram_title);
    let has_acc_title = model.acc_title.as_deref().is_some_and(|s| !s.is_empty());
    let has_acc_descr = model.acc_descr.as_deref().is_some_and(|s| !s.is_empty());
    #[cfg(feature = "layout-layered")]
    let layered_paint = options.route.layered();

    let _g_render_svg = timing.section(&mut timings.render_svg);
    let mut out = BoundedSvgOutput::new(ctx.work_meter);
    let aria_labelledby = has_acc_title.then(|| format!("chart-title-{diagram_id}"));
    let aria_describedby = has_acc_descr.then(|| format!("chart-desc-{diagram_id}"));
    let root_context = &options.viewport;
    let mut root_chrome = root_svg::RootChrome::new(diagram_id, "stateDiagram");
    #[cfg(feature = "layout-layered")]
    if layered_paint.is_some_and(|paint| paint.routes.is_none()) {
        root_chrome.extra_attrs = &[("data-layout-fallback", "dagre")];
    }
    root_chrome.class = Some("statediagram");
    root_chrome.aria_labelledby = aria_labelledby.as_deref();
    root_chrome.aria_describedby = aria_describedby.as_deref();
    root_chrome.dom = root_svg::RootDomProfile {
        aria_attr_order: root_svg::SvgRootAriaAttrOrder::LabelledbyThenDescribedby,
        trailing_newline: false,
        ..root_svg::RootDomProfile::default()
    };
    let root_document = root_context.begin_document(
        &mut out,
        root_svg::DeferredRootSpec::mermaid(state_render_settings.use_max_width),
        root_chrome,
    )?;
    ctx.work_meter.checkpoint(OperationPhase::Emit)?;

    if has_acc_title {
        let _ = write!(
            &mut out,
            r#"<title id="chart-title-{}">{}"#,
            diagram_id,
            escape_xml_display(model.acc_title.as_deref().unwrap_or_default())
        );
        out.push_str("</title>");
    }
    if has_acc_descr {
        let _ = write!(
            &mut out,
            r#"<desc id="chart-desc-{}">{}"#,
            diagram_id,
            escape_xml_display(model.acc_descr.as_deref().unwrap_or_default())
        );
        out.push_str("</desc>");
    }
    out.checkpoint()?;

    // Mermaid emits a single `<style>` element with diagram-scoped CSS. Stream it directly into
    // the bounded document so a large public diagram id or class catalog cannot allocate an
    // unbounded temporary stylesheet before `MaxSvgBytes` admission.
    out.push_str("<style>");
    write_state_css(
        &mut XmlTextOutput::new(&mut out),
        diagram_id,
        style_plan,
        ctx.uses_canonical_routes(),
    )?;
    #[cfg(feature = "layout-grid")]
    if ctx.uses_grid() {
        grid::write_native_label_css(
            &mut XmlTextOutput::new(&mut out),
            CssSelectorDiagramId(diagram_id),
            style_plan,
        );
    }
    out.push_str("</style>");
    out.checkpoint()?;

    // Mermaid wraps diagram content (defs + root) in a single `<g>` element.
    out.push_str("<g>");
    state_markers(&mut out, diagram_id, &ctx);

    // `svg.getBBox()` does not include `<style>` and typically excludes non-rendered `<defs>`
    // content from the rendered bbox. Scan only the rendered graph payload to reduce overhead
    // in our SVG bounds approximation.
    let bounds_scan_start = out.len();
    let mut detail = StateRenderDetails::default();
    let mut viewport = StateViewport::new(ctx.work_meter, ctx.uses_native_paint());
    let mut elk_bounds =
        (ctx.uses_elk_adapter_dom && !viewport.is_painted() && roots.keys().all(Option::is_none))
            .then(FlatElkBounds::default);
    let mut edge_scratch = StateEdgePathScratch::default();
    // Unthemed/Clear output keeps Mermaid's single hierarchy. Body effects split the entire
    // hierarchy, rather than just each local root, to keep nested depth behind outer labels.
    for &pass in state_render_passes(&ctx) {
        render_state_roots(
            &mut out,
            &ctx,
            &roots,
            (0.0, 0.0),
            timing,
            &mut detail,
            &mut viewport,
            &mut elk_bounds,
            &mut edge_scratch,
            pass,
        )?;
    }
    drop(edge_scratch);
    let bounds_scan_end = out.len();

    out.push_str("</g>");
    state_root_defs(&mut out, diagram_id, style_plan);
    out.checkpoint()?;

    drop(_g_render_svg);

    let mut viewbox_svg_scan = std::time::Duration::ZERO;
    let _g_viewbox = timing.section(&mut timings.viewbox);
    let classic_bounds = if viewport.is_painted() {
        None
    } else if let Some(bounds) = elk_bounds {
        viewport.finish_incremental_classic_bounds()?;
        bounds.finish()
    } else {
        let _g_scan = timing.section(&mut viewbox_svg_scan);
        viewport.classic_geometry_bounds(&out.as_str()[bounds_scan_start..bounds_scan_end])?
    };
    let measured_title = diagram_title
        .filter(|_| viewport.is_painted())
        .map(|title| {
            let max_width = root_context.fit_ink_width(crate::state::STATE_VIEWPORT_PADDING);
            MeasuredTitle::prepare(
                title,
                style_plan.title_text_style(),
                max_width,
                measurer,
                ctx.work_meter,
            )
        })
        .transpose()?;
    let title_ink = measured_title
        .as_ref()
        .map(MeasuredTitle::extents)
        .or_else(|| {
            diagram_title.map(|title| {
                let title_style = style_plan.title_text_style();
                let (left, right) = measurer.measure_svg_title_bbox_x(title, title_style);
                let (ascent, descent) = svg_text_vertical_extents_px(
                    measurer,
                    title,
                    title_style,
                    svg_title_bbox_vertical_extents_px(title_style),
                );
                TitleExtents {
                    left,
                    right,
                    ascent,
                    descent,
                }
            })
        });
    let (paint_bounds, title_position) =
        viewport.finish(layout, classic_bounds, title_ink, title_top_margin)?;

    let root_bounds = root_svg::DiagramBounds::from_extents(
        paint_bounds.min_x,
        paint_bounds.min_y,
        paint_bounds.max_x,
        paint_bounds.max_y,
        crate::state::STATE_VIEWPORT_PADDING,
    );

    let root_document = root_context.finish_document(
        &mut out,
        root_document,
        root_svg::RootViewportSpec::mermaid(root_bounds, state_render_settings.use_max_width)
            .with_max_width(root_svg::RootMaxWidth::CssSixSignificant(root_bounds.width)),
    )?;

    drop(_g_viewbox);
    let _g_finalize = timing.section(&mut timings.finalize_svg);

    if let Some((title, at)) = measured_title.as_ref().zip(title_position) {
        title.write_text(
            &mut out,
            "statediagramTitleText",
            at,
            style_plan.title_style_attr(),
        )?;
    } else if let Some((title, [title_x, title_y])) = diagram_title.zip(title_position) {
        let _ = write!(
            &mut out,
            r#"<text text-anchor="middle" x="{}" y="{}" class="statediagramTitleText""#,
            fmt(title_x),
            fmt(title_y),
        );
        if !style_plan.title_style_attr().is_empty() {
            let _ = write!(
                &mut out,
                r#" style="{}""#,
                escape_attr_display(style_plan.title_style_attr())
            );
        }
        let _ = write!(&mut out, ">{}</text>", escape_xml_display(title));
        out.checkpoint()?;
    }
    out.push_str("</svg>\n");
    let out = out.finish()?;

    drop(_g_finalize);
    timings.total = total_timer
        .map(merman_model::runtime::OperationTimer::elapsed)
        .unwrap_or_default();
    if timing.is_enabled() {
        #[cfg(feature = "rough-svg")]
        let unique_count = detail.leaf_roughjs_unique.len();
        #[cfg(not(feature = "rough-svg"))]
        let unique_count = 0;
        eprintln!(
            "[render-timing] diagram=stateDiagram total={:?} deserialize={:?} build_ctx={:?} render_svg={:?} viewbox={:?} viewbox_svg_scan={:?} finalize={:?} root_calls={} clusters={:?} edge_paths={:?} edge_labels={:?} leaf_nodes={:?} leaf_style_parse={:?} leaf_roughjs={:?} leaf_roughjs_calls={} leaf_roughjs_unique={} leaf_measure={:?} leaf_label_html={:?} leaf_emit={:?} nested_roots={:?} self_loop_placeholders={:?}",
            timings.total,
            timings.deserialize_model,
            timings.build_ctx,
            timings.render_svg,
            timings.viewbox,
            viewbox_svg_scan,
            timings.finalize_svg,
            detail.root_calls,
            detail.clusters,
            detail.edge_paths,
            detail.edge_labels,
            detail.leaf_nodes,
            detail.leaf_nodes_style_parse,
            detail.leaf_nodes_roughjs,
            detail.leaf_roughjs_calls,
            unique_count,
            detail.leaf_nodes_measure,
            detail.leaf_nodes_label_html,
            detail.leaf_nodes_emit,
            detail.nested_roots,
            detail.self_loop_placeholders,
        );
    }
    root_document.complete(out)
}

fn prepare_state_line_hop_paths(
    ctx: &StateRenderCtx<'_>,
    effective_config: &dyn ConfigLookup,
) -> Result<FxHashMap<String, String>> {
    if ctx.style_plan.compatibility().native_edge_style()
        == Some(merman_theme_contract::v2::EdgeStyle::Sketch)
        || config_bool(effective_config, &["elk", "lineHops"]) == Some(false)
    {
        return Ok(FxHashMap::default());
    }
    ctx.work_meter.charge(ctx.edges.len())?;
    let point_count = ctx
        .edges
        .iter()
        .filter_map(|edge| ctx.layout_edges_by_id.get(edge.id.as_str()))
        .map(|edge| {
            ctx.elk_edge_paths
                .get(&edge.id)
                .map_or(edge.points.len(), Vec::len)
        })
        .fold(0usize, usize::saturating_add);
    ctx.work_meter.charge(point_count.saturating_mul(2))?;

    struct OwnedEdge<'a> {
        id: &'a str,
        points: Vec<LayoutPoint>,
        curve: Option<&'static str>,
        arrow_type_end: Option<&'a str>,
    }

    let mut owned_edges = Vec::new();
    for edge in ctx.edges {
        if state_is_hidden(ctx, edge.start.as_str())
            || state_is_hidden(ctx, edge.end.as_str())
            || state_is_hidden(ctx, edge.id.as_str())
        {
            continue;
        }
        let Some(layout_edge) = ctx.layout_edges_by_id.get(edge.id.as_str()).copied() else {
            continue;
        };
        let geometry = state_edge_prepare_geometry(
            ctx,
            layout_edge,
            Some(edge.arrow_type_end.as_str()),
            0.0,
            0.0,
        );
        let curve = state_elk_edge_curve(ctx, layout_edge);
        let mut points = geometry.data_points;
        let mut arrow_type_end = Some(edge.arrow_type_end.as_str());
        if let Some(trim) = state_transition_marker_trim(ctx, &edge.arrow_type_end) {
            merman_render_core::svg_edge_parity::edge_path::maybe_fix_corners(&mut points);
            state_trim_native_end(&mut points, trim, curve);
            arrow_type_end = None;
        }
        owned_edges.push(OwnedEdge {
            id: edge.id.as_str(),
            points,
            curve: Some(curve),
            arrow_type_end,
        });
    }

    let edges: Vec<_> = owned_edges
        .iter()
        .map(|edge| LineHopEdge {
            id: edge.id,
            points: &edge.points,
            curve: edge.curve,
            arrow_type_start: None,
            arrow_type_end: edge.arrow_type_end,
        })
        .collect();
    Ok(
        elk_line_hop_paths(effective_config, &edges, ctx.work_meter)?
            .into_iter()
            .map(|(id, path)| (id.to_owned(), path))
            .collect(),
    )
}

#[allow(
    clippy::too_many_arguments,
    reason = "The SVG writer takes geometry, resolved styles, and terminal evidence separately."
)]
pub(super) fn render_state_roots(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    roots: &StateRootBuckets<'_>,
    origin: (f64, f64),
    timing: super::timing::RenderTiming,
    details: &mut StateRenderDetails,
    viewport: &mut StateViewport<'_>,
    elk_bounds: &mut Option<FlatElkBounds>,
    edge_scratch: &mut StateEdgePathScratch,
    pass: StateRenderPass,
) -> Result<()> {
    let empty = StateRootContents::default();
    let mut stack = buffer(1)?;
    stack.push(open_state_root(
        out,
        ctx,
        None,
        roots.get(&None).unwrap_or(&empty),
        origin,
        timing,
        details,
        viewport,
        elk_bounds,
        edge_scratch,
        pass,
    )?);
    while let Some(frame) = stack.last_mut() {
        if let Some(&child) = frame.children.next() {
            let origin = frame.origin;
            stack.try_reserve(1).map_err(|_| allocation_failed())?;
            let nested_start = timing.start();
            let mut child_frame = open_state_root(
                out,
                ctx,
                Some(child),
                roots.get(&Some(child)).unwrap_or(&empty),
                origin,
                timing,
                details,
                viewport,
                elk_bounds,
                edge_scratch,
                pass,
            )?;
            child_frame.nested_start = nested_start;
            stack.push(child_frame);
        } else if let Some(frame) = stack.pop() {
            close_state_root(out, ctx, frame, timing, details, viewport, pass)?;
        }
    }
    Ok(())
}

struct StateRootFrame<'bucket, 'model> {
    contents: &'bucket StateRootContents<'model>,
    origin: (f64, f64),
    parent_paint_origin: kurbo::Vec2,
    root_start: usize,
    children_start: usize,
    children: std::slice::Iter<'bucket, &'model str>,
    nested_start: Option<merman_model::runtime::OperationTimer>,
}

#[allow(
    clippy::too_many_arguments,
    reason = "The SVG writer takes geometry, resolved styles, and terminal evidence separately."
)]
fn open_state_root<'bucket, 'model>(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    root: Option<&str>,
    contents: &'bucket StateRootContents<'model>,
    parent_origin: (f64, f64),
    timing: super::timing::RenderTiming,
    details: &mut StateRenderDetails,
    viewport: &mut StateViewport<'_>,
    elk_bounds: &mut Option<FlatElkBounds>,
    edge_scratch: &mut StateEdgePathScratch,
    pass: StateRenderPass,
) -> Result<StateRootFrame<'bucket, 'model>> {
    details.root_calls += 1;
    ctx.work_meter.charge_emit_work(1)?;
    let (parent_origin_x, parent_origin_y) = parent_origin;

    // Mermaid's dagre-wrapper uses a fixed graph margin (`marginx/marginy=8`). For nested state
    // roots (extracted cluster graphs), Mermaid keeps the root cluster frame at x/y=8 in the
    // nested coordinate space and compensates via the root group's `translate(...)`.
    //
    // If we anchor the nested origin at the cluster's top-left, the emitted cluster rect starts at
    // (0,0) and the root group's transform drifts from upstream DOM. Shift the origin by the fixed
    // margin so nested roots start at (8,8), matching Mermaid's SVG structure more closely.
    const GRAPH_MARGIN_PX: f64 = 8.0;

    let (origin_x, origin_y, translation, root_translation) = if let Some(root_id) = root {
        if let Some(c) = ctx.layout_clusters_by_id.get(root_id).copied() {
            let left = c.x - c.width / 2.0;
            let top = c.y - c.height / 2.0;
            let origin_x = left - GRAPH_MARGIN_PX;
            let origin_y = top - GRAPH_MARGIN_PX;
            let tx = origin_x - parent_origin_x;
            let ty = origin_y - parent_origin_y;
            let (origin_x, origin_y) = if ctx.uses_canonical_routes() {
                (
                    parent_origin_x + canonicalize_number(tx),
                    parent_origin_y + canonicalize_number(ty),
                )
            } else {
                (origin_x, origin_y)
            };
            (origin_x, origin_y, state_svg_offset(tx, ty), Some((tx, ty)))
        } else {
            (
                parent_origin_x,
                parent_origin_y,
                kurbo::Vec2::ZERO,
                Some((0.0, 0.0)),
            )
        }
    } else {
        (parent_origin_x, parent_origin_y, kurbo::Vec2::ZERO, None)
    };
    let parent_paint_origin = viewport.enter_root(translation);
    let root_start = out.len();

    let emits_svg = viewport.emits_svg();
    if emits_svg {
        out.push_str(r#"<g class="root""#);
        if let Some((tx, ty)) = root_translation {
            let _ = write!(out, r#" transform="translate({}, {})""#, fmt(tx), fmt(ty));
        }
        if pass == StateRenderPass::Depth {
            out.push_str(r#" data-state-depth="true""#);
        }
        out.push('>');
    }

    // clusters
    let _g_clusters = detail_guard(timing, &mut details.clusters);
    let mut struck_titles = String::new();
    if emits_svg {
        out.push_str(r#"<g class="clusters">"#);
    }
    let cluster_start = out.len();
    if let Some(root_id) = root {
        render_state_cluster(
            out,
            ctx,
            root_id,
            origin_x,
            origin_y,
            pass,
            viewport,
            &mut struck_titles,
        )?;
        out.checkpoint()?;
    }

    for &cluster_id in &contents.clusters {
        ctx.work_meter.charge_emit_work(1)?;
        if ctx.nodes_by_id[cluster_id].shape == "noteGroup" {
            if pass != StateRenderPass::Foreground {
                render_state_note_cluster(out, ctx, cluster_id, (origin_x, origin_y), viewport)?;
            }
        } else {
            render_state_cluster(
                out,
                ctx,
                cluster_id,
                origin_x,
                origin_y,
                pass,
                viewport,
                &mut struck_titles,
            )?;
            out.checkpoint()?;
        }
    }

    if pass != StateRenderPass::Foreground {
        for &cluster_id in &contents.notes {
            ctx.work_meter.charge_emit_work(1)?;
            render_state_note_cluster(out, ctx, cluster_id, (origin_x, origin_y), viewport)?;
        }
    }
    if emits_svg {
        include_elk_fragment(elk_bounds, out, cluster_start, viewport)?;
        out.push_str("</g>");
    }
    drop(_g_clusters);

    if pass != StateRenderPass::Depth {
        // edge paths
        let _g_edge_paths = detail_guard(timing, &mut details.edge_paths);
        if emits_svg {
            out.push_str(if ctx.uses_elk_adapter_dom || ctx.uses_flat_routes() {
                r#"<g class="edges edgePaths">"#
            } else {
                r#"<g class="edgePaths">"#
            });
        }
        for &ordinal in &contents.edges {
            let edge = &ctx.edges[ordinal];
            if !ctx.uses_flat_routes()
                && let Some(layout_edge) = ctx.layout_edges_by_id.get(edge.id.as_str())
            {
                let original_path_work = ctx
                    .elk_edge_paths
                    .get(&layout_edge.id)
                    .map_or(layout_edge.points.len(), Vec::len);
                ctx.work_meter.charge(original_path_work)?;
            }
            let edge_start = out.len();
            render_state_edge_path(
                out,
                ctx,
                edge,
                (origin_x, origin_y),
                edge_scratch,
                viewport,
                #[cfg(feature = "layout-shoal")]
                ordinal,
            )?;
            ctx.work_meter.checkpoint(OperationPhase::Emit)?;
            include_elk_fragment(elk_bounds, out, edge_start, viewport)?;
        }
        if emits_svg {
            out.push_str("</g>");
        }
        drop(_g_edge_paths);

        // edge labels
        let _g_edge_labels = detail_guard(timing, &mut details.edge_labels);
        if emits_svg {
            out.push_str(r#"<g class="edgeLabels">"#);
        }
        if !ctx.uses_grid() {
            for &ordinal in &contents.edges {
                let edge = &ctx.edges[ordinal];
                if !ctx.uses_layered()
                    && !ctx.uses_canonical_routes()
                    && let Some(layout_edge) = ctx.layout_edges_by_id.get(edge.id.as_str())
                {
                    let original_path_work = ctx
                        .elk_edge_paths
                        .get(&layout_edge.id)
                        .map_or(layout_edge.points.len(), Vec::len);
                    ctx.work_meter.charge(original_path_work)?;
                }
                let label_start = out.len();
                render_state_edge_label(out, ctx, edge, origin_x, origin_y, viewport)?;
                out.checkpoint()?;
                include_elk_fragment(elk_bounds, out, label_start, viewport)?;
            }
        }
        if emits_svg {
            out.push_str("</g>");
            if !struck_titles.is_empty() {
                out.push_str(r#"<g class="merman-struck-cluster-titles">"#);
                out.push_str(&struck_titles);
                out.push_str("</g>");
            }
        }
        drop(_g_edge_labels);
    }

    // Keep the same structural CSS ancestry in both passes, including nested .nodes owners.
    if emits_svg {
        out.push_str(r#"<g class="nodes">"#);
    }
    if pass == StateRenderPass::Depth {
        render_state_node_shadows(out, ctx, &contents.leaves, (origin_x, origin_y), viewport)?;
    } else {
        let leaf_start = timing.start();
        for &(_, id) in &contents.leaves {
            let node_start = out.len();
            render_state_node_svg(out, ctx, id, origin_x, origin_y, timing, details, viewport)?;
            out.checkpoint()?;
            include_elk_fragment(elk_bounds, out, node_start, viewport)?;
        }
        if let Some(s) = leaf_start {
            details.leaf_nodes += s.elapsed();
        }
    }

    #[cfg(feature = "layout-grid")]
    if ctx.uses_grid() && ctx.include_edges && pass != StateRenderPass::Depth {
        #[cfg(feature = "native-compact")]
        let use_scene = viewport.scene.is_some();
        #[cfg(not(feature = "native-compact"))]
        let use_scene = false;
        if use_scene {
            for &ordinal in &contents.edges {
                render_state_edge_label(
                    out,
                    ctx,
                    &ctx.edges[ordinal],
                    origin_x,
                    origin_y,
                    viewport,
                )?;
            }
        } else {
            grid::write_labels(out, ctx)?;
            if viewport.is_painted() {
                viewport.include_grid_labels(ctx)?;
            }
        }
    }

    Ok(StateRootFrame {
        contents,
        origin: (origin_x, origin_y),
        parent_paint_origin,
        root_start,
        children_start: out.len(),
        children: contents.nested.iter(),
        nested_start: None,
    })
}

fn close_state_root(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    frame: StateRootFrame<'_, '_>,
    timing: super::timing::RenderTiming,
    details: &mut StateRenderDetails,
    viewport: &mut StateViewport<'_>,
    pass: StateRenderPass,
) -> Result<()> {
    let (origin_x, origin_y) = frame.origin;
    let children_len = out.len() - frame.children_start;

    // Dagre adds dummy edgeLabel nodes for self loops; ELK retains the original edges.
    if ctx.include_edges
        && !ctx.uses_elk_adapter_dom
        && !ctx.uses_canonical_routes()
        && !ctx.uses_flat_routes()
        && pass != StateRenderPass::Depth
    {
        let _g_placeholders = detail_guard(timing, &mut details.self_loop_placeholders);
        for &ordinal in &frame.contents.edges {
            ctx.work_meter.charge_emit_work(1)?;
            let edge = &ctx.edges[ordinal];
            if edge.start != edge.end {
                continue;
            }

            let start = edge.start.as_str();
            let id1 = format!("{start}---{start}---1");
            let id2 = format!("{start}---{start}---2");

            for id in [id1, id2] {
                let (cx, cy) = ctx
                    .layout_nodes_by_id
                    .get(id.as_str())
                    .map(|n| {
                        let x = (n.x - n.width / 2.0) - origin_x;
                        let y = (n.y - n.height / 2.0) - origin_y;
                        (x, y)
                    })
                    .unwrap_or((0.0, 0.0));
                viewport.include_rect(state_svg_rect(cx, cy, 0.1, 0.1), 0.0)?;
                #[cfg(feature = "native-compact")]
                if viewport.scene.is_some() {
                    continue;
                }
                if ctx.html_labels {
                    let _ = write!(
                        out,
                        r#"<g class="label edgeLabel" id="{}" transform="translate({}, {})"><rect width="0.1" height="0.1"/><g class="label" style="" transform="translate(0, 0)"><rect/><foreignObject width="0" height="0"><div xmlns="http://www.w3.org/1999/xhtml" style="display: table-cell; white-space: nowrap; line-height: 1.5; max-width: 10px; text-align: center;"><span class="nodeLabel"></span></div></foreignObject></g></g>"#,
                        escape_attr_display(&id),
                        fmt_display(cx),
                        fmt_display(cy),
                    );
                } else {
                    let _ = write!(
                        out,
                        r#"<g class="label edgeLabel" id="{}" transform="translate({}, {})"><rect width="0.1" height="0.1"/><g class="label" style="" transform="translate(0, 0)"><rect/></g></g>"#,
                        escape_attr_display(&id),
                        fmt_display(cx),
                        fmt_display(cy),
                    );
                }
                out.checkpoint()?;
            }
        }
        drop(_g_placeholders);
    }

    if viewport.emits_svg() {
        out.push_str("</g>");
        out.push_str("</g>");
    }
    viewport.leave_root(
        frame.parent_paint_origin,
        out.len() - frame.root_start - children_len,
    );
    if let Some(start) = frame.nested_start {
        details.nested_roots += start.elapsed();
    }
    out.checkpoint()
}

#[cfg(feature = "rough-svg")]
fn state_hand_drawn_rect_paths(
    rough: &super::roughjs::StateRoughGeometry<'_>,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    stroke_width: f64,
    stroke_dasharray: &str,
) -> (String, String) {
    let path = format!(
        "M{x},{y} L{},{} L{},{} L{},{} Z",
        x + width,
        y,
        x + width,
        y + height,
        x,
        y + height,
    );
    rough
        .rough_closed_path(&path, stroke_width as f32, stroke_dasharray)
        .unwrap_or_else(|| (path.clone(), path))
}

#[cfg(feature = "rough-svg")]
fn state_hand_drawn_terminal_style(property: &str, compatibility: &str, direct: &str) -> String {
    format!("{property}:{compatibility};{direct}")
}

fn render_state_note_cluster(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    id: &str,
    (origin_x, origin_y): (f64, f64),
    viewport: &mut StateViewport<'_>,
) -> Result<()> {
    let Some(&cluster) = ctx.layout_clusters_by_id.get(id) else {
        return Ok(());
    };
    let x = (cluster.x - cluster.width / 2.0) - origin_x;
    let y = (cluster.y - cluster.height / 2.0) - origin_y;
    viewport.include_rect(
        state_svg_rect(x, y, cluster.width.max(1.0), cluster.height.max(1.0)),
        0.0,
    )?;
    #[cfg(feature = "native-compact")]
    if viewport.scene.is_some() {
        return Ok(());
    }
    let dom_id = state_node_scoped_dom_id(ctx, id);
    let _ = write!(out, r#"<g id="{}" class="note-cluster""#, dom_id);
    if ctx.uses_canonical_routes() {
        let _ = write!(
            out,
            r#" data-et="cluster" data-id="{}""#,
            escape_attr_display(id)
        );
    }
    let _ = write!(
        out,
        r#"><rect x="{}" y="{}" width="{}" height="{}" fill="none"/></g>"#,
        fmt_display(x),
        fmt_display(y),
        fmt_display(cluster.width.max(1.0)),
        fmt_display(cluster.height.max(1.0)),
    );
    out.checkpoint()?;
    Ok(())
}

fn render_state_cluster(
    out: &mut impl SvgOutput,
    ctx: &StateRenderCtx<'_>,
    cluster_id: &str,
    origin_x: f64,
    origin_y: f64,
    pass: StateRenderPass,
    viewport: &mut StateViewport<'_>,
    struck_titles: &mut String,
) -> Result<()> {
    use crate::state::StateNodeKind;

    let Some(cluster) = ctx.layout_clusters_by_id.get(cluster_id).copied() else {
        return Ok(());
    };

    let data_look = state_data_look(ctx);
    let effective_look = state_effective_look(ctx);

    let shape = ctx
        .nodes_by_id
        .get(cluster_id)
        .copied()
        .map(|n| n.shape.as_str())
        .unwrap_or("");
    if shape == "divider" && pass == StateRenderPass::Foreground {
        return Ok(());
    }

    let class = ctx
        .nodes_by_id
        .get(cluster_id)
        .copied()
        .map(|n| n.css_classes.trim())
        .filter(|c| !c.is_empty())
        .unwrap_or("statediagram-state statediagram-cluster");

    let left = cluster.x - cluster.width / 2.0;
    let top = cluster.y - cluster.height / 2.0;
    let x = left - origin_x;
    let y = top - origin_y;
    let uses_canonical_routes = ctx.uses_canonical_routes();
    let dom_id = state_node_scoped_dom_id(ctx, cluster_id);
    let cluster_node = ctx.nodes_by_id.get(cluster_id).copied();
    let node_style = ctx.style_plan.node(cluster_id);
    let stroke_width_override =
        node_style.and_then(crate::state::StateNodeStylePlan::stroke_width_override);
    let compatibility = ctx.style_plan.compatibility();
    let body_surface = || {
        cluster_node
            .and_then(|node| compatibility.node_shape_surface(node, StateNodeKind::Composite))
    };
    let width = cluster.width.max(1.0);
    let height = cluster.height.max(1.0);
    let viewport_stroke_width = |surface| {
        stroke_width_override.unwrap_or_else(|| compatibility.terminal_stroke_width_value(surface))
    };
    let composite_paint = ctx.composite_paints.get_full(cluster_id);
    let body_style = node_style
        .map(crate::state::StateNodeStylePlan::shape_style_attr)
        .unwrap_or_default();
    #[cfg(feature = "rough-svg")]
    let body_fill_path_style = node_style
        .map(crate::state::StateNodeStylePlan::fill_path_style_attr)
        .unwrap_or_default();
    #[cfg(feature = "rough-svg")]
    let body_stroke_path_style = node_style
        .map(crate::state::StateNodeStylePlan::stroke_path_style_attr)
        .unwrap_or_default();
    let emits_svg = viewport.emits_svg();
    let opacity_style = node_style
        .map(crate::state::StateNodeStylePlan::composite_opacity_style_attr)
        .filter(|style| !style.is_empty());
    let group_opacity_attr = opacity_style
        .filter(|_| emits_svg && ctx.html_labels)
        .map(|style| format!(r#" style="{}""#, escape_attr(style)))
        .unwrap_or_default();
    let shape_opacity_style = opacity_style
        .filter(|_| !ctx.html_labels)
        .unwrap_or_default();
    let label_style = node_style
        .map(crate::state::StateNodeStylePlan::label_style_attr)
        .unwrap_or_default();
    let label_div_prefix = node_style
        .map(crate::state::StateNodeStylePlan::div_style_prefix)
        .unwrap_or_default();
    let adaptive_title_ink = composite_paint.and_then(|(_, _, paint)| paint.adaptive_title_ink);
    let adapted_title_style = if emits_svg {
        merman_render_core::theme_svg::edge_label_background::text_ink_style(
            label_style,
            adaptive_title_ink,
            ctx.html_labels,
        )
    } else {
        std::borrow::Cow::Borrowed("")
    };
    let title_style = adapted_title_style.as_ref();
    let title_div_prefix = label_div_prefix;
    let radius_override = node_style.and_then(crate::state::StateNodeStylePlan::radius_override);
    let outer_radius_override =
        node_style.and_then(crate::state::StateNodeStylePlan::composite_outer_radius_override);
    let radius_attributes = |radius: Option<f64>| {
        radius
            .map(|radius| {
                format!(
                    r#" rx="{}" ry="{}""#,
                    fmt(radius.max(0.0)),
                    fmt(radius.max(0.0))
                )
            })
            .unwrap_or_default()
    };
    let radius_attrs = if emits_svg {
        radius_attributes(radius_override)
    } else {
        String::new()
    };
    let outer_radius_attrs = if emits_svg {
        radius_attributes(outer_radius_override)
    } else {
        String::new()
    };

    if emits_svg {
        let _ = write!(out, r#"<g class="{}""#, escape_attr(class));
        let is_cluster_depth = pass == StateRenderPass::Depth && shape != "divider";
        if is_cluster_depth {
            out.push_str(r#" data-state-depth="cluster""#);
        } else {
            let _ = write!(out, r#" id="{}""#, dom_id);
            if uses_canonical_routes {
                let element = if shape == "divider" {
                    "divider"
                } else {
                    "cluster"
                };
                let _ = write!(out, r#" data-et="{element}""#);
            }
        }
        if uses_canonical_routes || (!is_cluster_depth && shape != "divider") {
            let _ = write!(out, r#" data-id="{}""#, escape_attr(cluster_id));
        }
        let _ = write!(out, r#" data-look="{}""#, escape_attr(data_look));
        if ctx.palette_size > 0
            && let Some(color_index) = ctx
                .nodes_by_id
                .get(cluster_id)
                .and_then(|node| node.color_index)
        {
            let _ = write!(
                out,
                r#" data-color-id="color-{}""#,
                color_index % ctx.palette_size
            );
        }
        out.push('>');
    }

    if shape == "divider" {
        #[cfg(feature = "rough-svg")]
        if effective_look == "handDrawn" {
            let surface =
                body_surface().expect("State divider cluster must have a compatibility surface");
            let fill = compatibility.terminal_paint_css(
                surface,
                crate::state::StateTerminalPaintProperty::Fill,
                ctx.diagram_id,
            );
            let stroke = compatibility.terminal_paint_css(
                surface,
                crate::state::StateTerminalPaintProperty::Stroke,
                ctx.diagram_id,
            );
            let stroke_width = compatibility.terminal_stroke_width_value(surface);
            let rough = ctx.rough_geometry("state.cluster.divider", cluster_id)?;
            let (fill_d, stroke_d) =
                state_hand_drawn_rect_paths(&rough, x, y, width, height, stroke_width, "5");
            viewport.include_rough_pair(
                &fill_d,
                &stroke_d,
                kurbo::Vec2::ZERO,
                [0.0, viewport_stroke_width(surface)],
            )?;
            let fill_style = state_hand_drawn_terminal_style("fill", &fill, body_fill_path_style);
            let stroke_style =
                state_hand_drawn_terminal_style("stroke", &stroke, body_stroke_path_style);
            let _ = write!(
                out,
                r#"<g class="divider"><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="5" style="{}"/></g></g>"#,
                escape_attr(&fill_d),
                escape_attr(&fill),
                escape_attr(&fill_style),
                escape_attr(&stroke_d),
                escape_attr(&stroke),
                fmt(stroke_width),
                escape_attr(&stroke_style),
            );
            return Ok(());
        }
        if viewport.is_painted() {
            let stroke_width = body_surface().map_or(0.0, viewport_stroke_width);
            viewport.include_rect(state_svg_rect(x, y, width, height), stroke_width / 2.0)?;
        }
        #[cfg(feature = "native-compact")]
        if let Some((scene, origin)) = viewport.scene_origin() {
            use super::compact;
            let surface = body_surface()
                .unwrap_or(crate::state::StateTerminalSurface::CompositeDividerClassic);
            let mut paint = compact::surface_paint(ctx, surface, node_style)?;
            if let Some(stroke) = &mut paint.stroke {
                stroke.dash = Some([10.0, 10.0]);
            }
            return scene.push(
                ctx,
                Some(cluster_id),
                compact::SceneRole::Cluster,
                origin,
                vec![compact::rect(
                    state_svg_rect(x, y, width, height),
                    radius_override.unwrap_or(0.0),
                    paint,
                )],
                None,
            );
        }
        let _ = write!(
            out,
            r#"<g><rect class="divider" style="{}"{} x="{}" y="{}" width="{}" height="{}" data-look="{}"/></g></g>"#,
            escape_attr(body_style),
            radius_attrs,
            fmt(x),
            fmt(y),
            fmt(width),
            fmt(height),
            escape_attr(data_look),
        );
        return Ok(());
    }

    let title = ctx
        .nodes_by_id
        .get(cluster_id)
        .copied()
        .map(state_node_label_text)
        .unwrap_or_else(|| cluster_id.to_string());
    let measured_title = ctx
        .label_sidecar
        .measured_native_geometry(crate::state::StateLabelOwner::ClusterTitle(cluster_id));
    let title_width = cluster.title_label.width.max(0.0);
    let title_height = cluster.title_label.height.max(0.0);
    let (title_x, title_y) = if uses_canonical_routes {
        let title_x = cluster.title_label.x - title_width / 2.0 - origin_x;
        let title_y = cluster.title_label.y - title_height / 2.0 - origin_y;
        (title_x, title_y)
    } else {
        (
            x + (width - title_width) / 2.0,
            if ctx.html_labels || measured_title.is_some() {
                y + 1.0
            } else {
                y - 2.0
            },
        )
    };
    let (inner_y, inner_height) =
        composite_paint::composite_body_geometry(cluster, y, origin_y, uses_canonical_routes);
    #[cfg(feature = "native-compact")]
    if viewport.scene.is_some() {
        use super::compact;
        use merman_render_core::paint_scene::ScenePaint;
        let header = state_svg_rect(x, y, width, height);
        let body = state_svg_rect(x, inner_y, width, inner_height);
        let title_bounds = state_svg_rect(title_x, title_y, title_width, title_height);
        let header_surface = compatibility.composite_header_surface();
        let body_surface =
            body_surface().unwrap_or(crate::state::StateTerminalSurface::CompositeBodyClassic);
        if pass != StateRenderPass::Foreground {
            viewport.include_rect(header, viewport_stroke_width(header_surface) / 2.0)?;
            viewport.include_rect(body, viewport_stroke_width(body_surface) / 2.0)?;
        }
        if pass != StateRenderPass::Depth {
            viewport.include_rect(title_bounds, 0.0)?;
        }
        let Some((scene, origin)) = viewport.scene_origin() else {
            return Ok(());
        };
        let role = compact::SceneRole::Cluster;
        let radius = radius_override.unwrap_or(0.0);
        let outer_radius = outer_radius_override
            .unwrap_or(crate::state::StateCompatibilityPlan::CLASSIC_COMPOSITE_OUTER_RADIUS);
        if pass != StateRenderPass::Foreground {
            let mut paint = compact::surface_paint(ctx, header_surface, node_style)?;
            if !ctx.uses_native_paint() && ctx.html_labels {
                paint = compact::surface_paint(ctx, header_surface, None)?;
            }
            if composite_paint.is_some_and(|(_, _, paint)| paint.header_stops_at_body()) {
                let clip =
                    kurbo::Rect::new(header.x0, header.y0, header.x1, inner_y.min(header.y1));
                if clip.area() > 0.0 {
                    scene.push(
                        ctx,
                        Some(cluster_id),
                        role,
                        origin,
                        vec![compact::rect(
                            header,
                            outer_radius,
                            ScenePaint {
                                fill: paint.fill,
                                stroke: None,
                            },
                        )],
                        Some(clip),
                    )?;
                }
                paint.fill = None;
            }
            scene.push(
                ctx,
                Some(cluster_id),
                role,
                origin,
                vec![compact::rect(header, outer_radius, paint)],
                None,
            )?;
        }
        if pass != StateRenderPass::Depth {
            let text_style = node_style
                .map(crate::state::StateNodeStylePlan::text_style)
                .unwrap_or_else(|| ctx.style_plan.base_text_style());
            let default_ink = compatibility
                .composite_title_foreground
                .as_deref()
                .unwrap_or(if ctx.html_labels {
                    &compatibility.state_label_color
                } else {
                    &compatibility.text_color
                });
            let mut items = Vec::new();
            compact::Label {
                text: &title,
                measured: measured_title,
                position: [title_x, title_y],
                centered: false,
                style: text_style,
                ink: compact::label_ink(node_style, adaptive_title_ink.unwrap_or(default_ink)),
            }
            .append(&mut items, ctx)?;
            scene.push(ctx, Some(cluster_id), role, origin, items, None)?;
        }
        if pass != StateRenderPass::Foreground {
            let paint = compact::surface_paint(ctx, body_surface, node_style)?;
            scene.push(
                ctx,
                Some(cluster_id),
                role,
                origin,
                vec![compact::rect(body, radius, paint)],
                None,
            )?;
        }
        return Ok(());
    }
    let header_fill = if pass == StateRenderPass::Foreground {
        None
    } else {
        composite_paint.and_then(|(ordinal, _, paint)| {
            paint.write_header_fill(out, ctx.diagram_id, ordinal, y, inner_y)
        })
    };
    let authored_header = ctx.uses_native_paint();
    let fill_override = node_style.and_then(crate::state::StateNodeStylePlan::fill_override);
    let (outer_shape, inner_shape) = if pass == StateRenderPass::Foreground {
        (String::new(), String::new())
    } else if effective_look == "handDrawn" {
        #[cfg(not(feature = "rough-svg"))]
        unreachable!("handDrawn requires rough-svg");
        #[cfg(feature = "rough-svg")]
        {
            let body_surface =
                body_surface().expect("State composite body must have a compatibility surface");
            let header_surface = compatibility.composite_header_surface();
            let body_fill = compatibility.terminal_paint_css(
                body_surface,
                crate::state::StateTerminalPaintProperty::Fill,
                ctx.diagram_id,
            );
            let body_fill = fill_override.unwrap_or(&body_fill);
            let body_stroke = compatibility.terminal_paint_css(
                body_surface,
                crate::state::StateTerminalPaintProperty::Stroke,
                ctx.diagram_id,
            );
            let body_stroke_width = compatibility.terminal_stroke_width_value(body_surface);
            let clipped_header = uses_canonical_routes && header_fill.is_some();
            let header_fill = header_fill.map_or_else(
                || {
                    if authored_header && let Some(fill) = fill_override {
                        std::borrow::Cow::Borrowed(fill)
                    } else {
                        compatibility.terminal_paint_css(
                            header_surface,
                            crate::state::StateTerminalPaintProperty::Fill,
                            ctx.diagram_id,
                        )
                    }
                },
                std::borrow::Cow::Owned,
            );
            let header_stroke = compatibility.terminal_paint_css(
                header_surface,
                crate::state::StateTerminalPaintProperty::Stroke,
                ctx.diagram_id,
            );
            let header_stroke_width = compatibility.terminal_stroke_width_value(header_surface);
            let rough = ctx.rough_geometry("state.cluster.header", cluster_id)?;
            let (outer_fill_d, outer_stroke_d) = state_hand_drawn_rect_paths(
                &rough,
                x,
                y,
                width,
                height,
                header_stroke_width,
                "0 0",
            );
            let rough = ctx.rough_geometry("state.cluster.body", cluster_id)?;
            let (inner_fill_d, inner_stroke_d) = state_hand_drawn_rect_paths(
                &rough,
                x,
                inner_y,
                width,
                inner_height,
                body_stroke_width,
                "0 0",
            );
            let header_width = if ctx.html_labels {
                header_stroke_width
            } else {
                viewport_stroke_width(header_surface)
            };
            viewport.include_rough_pair(
                &outer_fill_d,
                &outer_stroke_d,
                kurbo::Vec2::ZERO,
                [0.0, header_width],
            )?;
            viewport.include_rough_pair(
                &inner_fill_d,
                &inner_stroke_d,
                kurbo::Vec2::ZERO,
                [0.0, viewport_stroke_width(body_surface)],
            )?;
            let mut header_fill_style = state_hand_drawn_terminal_style("fill", &header_fill, "");
            let mut header_stroke_style =
                state_hand_drawn_terminal_style("stroke", &header_stroke, "");
            let mut body_fill_style =
                state_hand_drawn_terminal_style("fill", body_fill, body_fill_path_style);
            let mut body_stroke_style =
                state_hand_drawn_terminal_style("stroke", &body_stroke, body_stroke_path_style);
            if clipped_header {
                // Class rules also target the rough paths in SVG text mode. Keep each paint on
                // its own path so a class fill cannot cover the clipped gradient or double the body.
                header_fill_style =
                    format!("fill:{header_fill} !important;stroke:none !important;");
                header_stroke_style.push_str("fill:none !important;");
                body_fill_style.insert_str(0, "stroke:none !important;");
                body_stroke_style.insert_str(0, "fill:none !important;");
            }
            header_fill_style.push_str(shape_opacity_style);
            header_stroke_style.push_str(shape_opacity_style);
            (
                format!(
                    r#"<g class="outer"><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/></g>"#,
                    escape_attr(&outer_fill_d),
                    escape_attr(&header_fill),
                    escape_attr(&header_fill_style),
                    escape_attr(&outer_stroke_d),
                    escape_attr(&header_stroke),
                    fmt(header_stroke_width),
                    escape_attr(&header_stroke_style),
                ),
                format!(
                    r#"<g class="inner"{group_opacity_attr}><path d="{}" stroke="none" stroke-width="0" fill="{}" style="{}"/><path d="{}" stroke="{}" stroke-width="{}" fill="none" stroke-dasharray="0 0" style="{}"/></g>"#,
                    escape_attr(&inner_fill_d),
                    escape_attr(body_fill),
                    escape_attr(&body_fill_style),
                    escape_attr(&inner_stroke_d),
                    escape_attr(&body_stroke),
                    fmt(body_stroke_width),
                    escape_attr(&body_stroke_style),
                ),
            )
        }
    } else {
        // SVG-mode classDef emits fill with importance on all cluster rects; native themes
        // also promote authored composite fill overrides onto `.outer` (both translucent gradient
        // headers and opaque fills) so dark/light headers match their authored title color.
        let mut header_style = if let Some(paint) = header_fill {
            let important = if (!ctx.html_labels || authored_header) && fill_override.is_some() {
                " !important"
            } else {
                ""
            };
            format!("fill:{paint}{important};")
        } else if authored_header && let Some(fill) = fill_override {
            format!("fill:{fill} !important;")
        } else {
            String::new()
        };
        header_style.push_str(shape_opacity_style);
        let header_rect_style = state_rect_style(&header_style, outer_radius_override);
        if viewport.is_painted() {
            let header_stroke = viewport_stroke_width(compatibility.composite_header_surface());
            let body_stroke = body_surface().map_or(0.0, viewport_stroke_width);
            viewport.include_rect(state_svg_rect(x, y, width, height), header_stroke / 2.0)?;
            viewport.include_rect(
                state_svg_rect(x, inner_y, width, inner_height),
                body_stroke / 2.0,
            )?;
        }
        (
            format!(
                r#"<rect class="outer" style="{}"{} x="{}" y="{}" width="{}" height="{}" data-look="{}"/>"#,
                escape_attr(&header_rect_style),
                outer_radius_attrs,
                fmt(x),
                fmt(y),
                fmt(width),
                fmt(height),
                escape_attr(data_look),
            ),
            format!(
                r#"<rect class="inner" style="{}"{} x="{}" y="{}" width="{}" height="{}"/>"#,
                escape_attr(&state_rect_style(body_style, radius_override)),
                radius_attrs,
                fmt(x),
                fmt(inner_y),
                fmt(width),
                fmt(inner_height),
            ),
        )
    };

    if pass != StateRenderPass::Foreground {
        let _ = write!(out, "<g{group_opacity_attr}>{outer_shape}</g>");
    }
    if pass == StateRenderPass::Depth {
        out.push_str(&inner_shape);
        out.push_str("</g>");
        return Ok(());
    }

    viewport.include_rect(
        state_svg_rect(title_x, title_y, title_width, title_height),
        0.0,
    )?;
    #[cfg(feature = "layout-shoal")]
    let title_struck = emits_svg
        && ctx
            .struck_group_titles
            .is_some_and(|titles| titles.contains(cluster_id));
    #[cfg(not(feature = "layout-shoal"))]
    let title_struck = false;
    let halo_color = if title_struck {
        let fallback = compatibility.composite_title_background.trim();
        Some(if fallback.is_empty() {
            "#ffffff"
        } else {
            fallback
        })
    } else {
        None
    };
    let emit_title = |dest: &mut String| {
        if ctx.html_labels {
            let positioning = if uses_canonical_routes {
                "display: block; text-align: center;"
            } else {
                "display: table-cell;"
            };
            let halo_css = halo_color.map_or_else(String::new, |color| {
                format!("-webkit-text-stroke:4px {color};paint-order:stroke fill;")
            });
            let label_div_style = format!(
                "{title_div_prefix}{halo_css}{positioning} white-space: nowrap; line-height: 1.5;"
            );
            let struck_attr = halo_color.map_or_else(String::new, |color| {
                format!(
                    r#" data-merman-title-struck="true" stroke="{}" stroke-width="4" stroke-linejoin="round" paint-order="stroke""#,
                    escape_attr(color),
                )
            });
            let _ = write!(
                dest,
                r#"<g class="cluster-label" style="{}" transform="translate({}, {})"{struck_attr}><foreignObject width="{}" height="{}"{}><div xmlns="http://www.w3.org/1999/xhtml" style="{}">{}</div></foreignObject></g>"#,
                escape_attr(title_style),
                fmt(title_x),
                fmt(title_y),
                fmt(title_width),
                fmt(title_height),
                html_label_overflow_attr(true, title_width, title_height),
                escape_attr(&label_div_style),
                crate::state::label_svg::state_node_label_plain_html_with_style(
                    &title,
                    (!title_style.is_empty() && authored_header).then_some(title_style),
                ),
            );
        } else {
            let title_dom = state_native_svg_text_label(
                &title,
                measured_title,
                false,
                (!title_style.is_empty()).then_some(title_style),
            );
            let struck_attr = halo_color.map_or_else(String::new, |color| {
                format!(
                    r#" data-merman-title-struck="true" stroke="{}" stroke-width="4" stroke-linejoin="round" paint-order="stroke""#,
                    escape_attr(color),
                )
            });
            let _ = write!(
                dest,
                r#"<g class="cluster-label" transform="translate({}, {})"{struck_attr}>{}</g>"#,
                fmt(title_x),
                fmt(title_y),
                title_dom,
            );
        }
    };
    if title_struck {
        emit_title(struck_titles);
    } else {
        let mut buf = String::new();
        emit_title(&mut buf);
        out.push_str(&buf);
    }
    out.push_str(&inner_shape);
    out.push_str("</g>");
    Ok(())
}
