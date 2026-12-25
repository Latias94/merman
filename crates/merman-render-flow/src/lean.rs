//! Classic, flat Flowchart preparation shared by the lean scene outputs.

mod paint;
mod text;

use text::{Label, LabelMeasure};

use std::sync::Arc;

use merman_layout_shoal as shoal;
use merman_model::{
    OperationPhase,
    families::flowchart::{
        FlowEdgeMarker, FlowEdgeVisibility, FlowchartLabelSourceOwner, FlowchartRenderContext,
        render_graph::RenderEdge as FlowEdge, render_graph::RenderGraph as FlowchartModel,
    },
    presentation::PresentationMetadata,
};
use merman_render_core::{
    Error, LayoutNode, Result,
    graph_layout::{contour::ShapePortProfile, shoal::contour_hint},
    layout_work::OperationLayoutWorkControl,
    paint_scene::{PaintScene, SceneEdgeLayers},
    resources::OperationWorkMeter,
    svg_css::SvgId,
    svg_output::SvgOutputProfile,
    text::TextMeasurer,
};
use merman_theme_contract::v2::Color;
use rustc_hash::FxHashMap;

use crate::{
    compact_style::{CompactStyle, CompactStyles},
    layout_config::FlowchartConfigView,
    node_geometry::{contour, flowchart_node_render_dimensions, resolve_flowchart_shape},
    shape_geometry::{
        FlowchartShapeGeometry, prepare_classic_shape, reserve_geometry, supports_classic_shape,
    },
    shapes::FlowchartShape,
};

const MARKER_SIZE: f64 = 10.0;

struct Node {
    label: Label,
    body: FlowchartShapeGeometry,
    profile: ShapePortProfile,
    style: CompactStyle,
}

struct Edge<'a> {
    source: &'a FlowEdge,
    label: Option<Label>,
    endpoints: [usize; 2],
    shaft_width: f64,
    style: CompactStyle,
}

fn unsupported(reason: &'static str) -> Error {
    Error::UnsupportedSvgOutputProfile {
        profile: SvgOutputProfile::NativeCompact,
        reason,
    }
}

fn invalid(message: &'static str) -> Error {
    Error::InvalidModel {
        message: message.into(),
    }
}

/// Measures classic shapes and text once, then shares the borrowed scene with either output.
#[allow(clippy::too_many_arguments)]
pub fn with_compact_scene<T>(
    model: &FlowchartModel,
    context: &FlowchartRenderContext,
    metadata: &PresentationMetadata,
    measurer: &dyn TextMeasurer,
    id: SvgId<'_>,
    meter: &Arc<OperationWorkMeter>,
    fit_width: Option<f64>,
    viewbox_padding: f64,
    canvas: Option<Color>,
    trusted_theme_css: bool,
    visit: impl FnOnce(&PaintScene<'_>, SceneEdgeLayers<'_>, SvgId<'_>) -> Result<T>,
) -> Result<T> {
    let cfg = &metadata.effective_config;
    merman_render_core::require_rough_svg(
        &metadata.diagram_type,
        merman_render_core::config::requests_rough_rendering(
            cfg.get_str("look"),
            cfg.get_str("theme"),
            false,
        ),
    )?;
    let config = FlowchartConfigView::new(cfg);
    if config.node_html_labels()
        || config.effective_html_labels()
        || cfg.get_str("look").is_some_and(|look| look != "classic")
        || cfg
            .get_str("flowchart.curve")
            .is_some_and(|curve| curve != "linear")
        || cfg.get_str("theme").is_some_and(|theme| theme != "default")
    {
        return Err(unsupported(
            "flowchart-requires-classic-linear-plain-labels",
        ));
    }
    merman_render_core::config::admit_compact_theme_css(
        cfg,
        trusted_theme_css,
        meter,
        "flowchart-authored-css",
    )?;
    if model.nodes.is_empty() || !model.subgraphs.is_empty() || metadata.title.is_some() {
        return Err(unsupported("flowchart-requires-flat-nonempty-graph"));
    }
    if !model.tooltips.is_empty()
        || model.edge_defaults.as_ref().is_some_and(|defaults| {
            defaults
                .interpolate
                .as_deref()
                .is_some_and(|curve| curve != "linear")
        })
    {
        return Err(unsupported("flowchart-styles-or-interaction"));
    }

    let styles = CompactStyles::new(model, meter, OperationPhase::Layout)?;
    let settings = config.layout_settings();
    let measure = LabelMeasure::new(measurer, settings.text_style, meter)?;
    let direction = match model.direction.as_deref().unwrap_or("TB") {
        "LR" => shoal::Direction::Right,
        "RL" => shoal::Direction::Left,
        "BT" => shoal::Direction::Up,
        "TB" | "TD" => shoal::Direction::Down,
        _ => return Err(invalid("invalid Flowchart direction")),
    };
    let (nodes, edges, solved) = OperationLayoutWorkControl::scope(Arc::clone(meter), |work| {
        let mut graph = shoal::Graph::default();
        graph.direction = direction;
        work.charge_adapter(model.nodes.len().saturating_add(model.edges.len()))?;
        graph.nodes = work.try_vec_with_capacity(model.nodes.len())?;
        graph.edges = work.try_vec_with_capacity(model.edges.len())?;
        let mut nodes = work.try_vec_with_capacity(model.nodes.len())?;
        let mut edges = work.try_vec_with_capacity(model.edges.len())?;
        let mut slots: FxHashMap<&str, usize> =
            work.try_hash_map(if model.indexed_endpoints().is_some() {
                0
            } else {
                model.nodes.len()
            })?;

        for node in &model.nodes {
            work.charge_adapter(1)?;
            let index = nodes.len();
            if model.indexed_endpoints().is_none() && slots.insert(&node.id, index).is_some() {
                return Err(invalid("duplicate Flowchart node ID"));
            }
            if node.is_subgraph_anchor()
                || node.link.is_some()
                || node.link_target.is_some()
                || node.have_callback
                || node.icon.is_some()
                || node.img.is_some()
                || node.classes.iter().any(|class| class == "clickable")
            {
                return Err(unsupported("flowchart-node-style-or-interaction"));
            }
            let shape =
                resolve_flowchart_shape(node.layout_shape.as_deref().unwrap_or("squareRect"))?;
            if !supports_classic_shape(shape) {
                return Err(unsupported("flowchart-node-shape"));
            }
            let source = context
                .svg_text_source(FlowchartLabelSourceOwner::Node(&node.id))
                .or_else(|| context.render_node_label(node))
                .unwrap_or(&node.id);
            let (style, label) = work.with_direct_meter(|_| {
                let style = styles.node(shape, &node.classes, &node.styles)?;
                let label = measure_label(
                    &measure,
                    source,
                    node.label_type.as_deref(),
                    settings.wrapping_width,
                )?;
                Ok((style, label))
            })?;
            let radii = style.rectangle_radii(shape);
            let (width, height) = flowchart_node_render_dimensions(
                node.layout_shape.as_deref(),
                label.metrics,
                settings.node_padding,
                false,
            );
            let measured = LayoutNode {
                id: work.try_string(&node.id)?,
                x: 0.0,
                y: 0.0,
                width: width.max(1.0),
                height: height.max(1.0),
                is_cluster: false,
                label_width: Some(label.metrics.width),
                label_height: Some(label.metrics.height),
            };
            let body = work.with_direct_meter(|meter| {
                prepare_classic_shape(
                    shape,
                    &measured,
                    label.size(),
                    settings.node_padding,
                    radii,
                    meter,
                )
            })?;
            let profile = if shape == FlowchartShape::Diamond {
                contour::decision(measured.width, measured.height)
            } else {
                contour::from_resolved_paint_metrics(
                    node,
                    shape,
                    &measured,
                    settings.node_padding,
                    false,
                    None,
                    radii.map(|[rx, ry]| (rx, ry)),
                )?
            };
            let size = shoal::Size {
                width: measured.width,
                height: measured.height,
            };
            let ordinal = u32::try_from(index).map_err(|_| invalid("too many Flowchart nodes"))?;
            let mut spec = shoal::NodeSpec::new(size, ordinal);
            spec.contour = contour_hint(&profile, size);
            let (normal, transverse) =
                if matches!(direction, shoal::Direction::Left | shoal::Direction::Right) {
                    (shoal::Side::Left, shoal::Side::Top)
                } else {
                    (shoal::Side::Top, shoal::Side::Left)
                };
            spec.port_span = Some(profile.port_span(normal));
            spec.perpendicular_port_span = Some(profile.port_span(transverse));
            spec.anchor_y = profile.anchor_y();
            graph.nodes.push(spec);
            nodes.push(Node {
                label,
                body,
                profile,
                style,
            });
        }

        for (index, edge) in model.edges.iter().enumerate() {
            work.charge_adapter(1)?;
            if edge.visibility != FlowEdgeVisibility::Visible
                || edge.from == edge.to
                || edge.is_user_defined_id
                || !edge.classes.is_empty()
                || edge.animate.is_some()
                || edge.animation.is_some()
                || edge.step.is_some()
                || edge
                    .interpolate
                    .as_deref()
                    .is_some_and(|curve| curve != "linear")
            {
                return Err(unsupported("flowchart-edge-shape-or-style"));
            }
            let style = if edge.style.is_empty() {
                styles.edge(edge)?
            } else {
                work.with_direct_meter(|_| styles.edge(edge))?
            };
            let endpoints = if let Some(pairs) = model.indexed_endpoints() {
                let pair = pairs[index].map(|id| id as usize);
                if pair.iter().any(|&slot| slot >= nodes.len()) {
                    return Err(invalid("missing Flowchart endpoint"));
                }
                pair
            } else {
                let mut endpoints = [0; 2];
                for (slot, owner) in endpoints.iter_mut().zip([&edge.from, &edge.to]) {
                    *slot = *slots
                        .get(owner.as_str())
                        .ok_or_else(|| invalid("missing Flowchart endpoint"))?;
                }
                endpoints
            };
            let [source, target] =
                endpoints.map(|i| shoal::Endpoint::Node(shoal::NodeId(i as u32)));
            let mut spec = shoal::EdgeSpec::new(source, target);
            let label = context
                .svg_text_source(FlowchartLabelSourceOwner::Edge(index))
                .or_else(|| context.render_edge_label(index, edge))
                .filter(|label| !label.is_empty())
                .map(|label| {
                    work.with_direct_meter(|_| {
                        measure_label(
                            &measure,
                            label,
                            edge.label_type.as_deref(),
                            settings.edge_label_wrapping_width,
                        )
                    })
                })
                .transpose()?;
            spec.label = label.as_ref().map(|label| shoal::Size {
                width: label.metrics.width + 4.0,
                height: label.metrics.height,
            });
            spec.start_marker = marker_metrics(edge.start_marker)?;
            spec.end_marker = marker_metrics(edge.end_marker)?;
            spec.min_rank_span = u32::try_from(edge.length.max(1))
                .map_err(|_| invalid("invalid Flowchart edge length"))?;
            let shaft_width = style
                .stroke_width()
                .unwrap_or_else(|| paint::shaft_width(edge.stroke_kind));
            spec.shaft_width = shaft_width;
            graph.edges.push(spec);
            edges.push(Edge {
                source: edge,
                label,
                endpoints,
                shaft_width,
                style,
            });
        }

        let mut options = shoal::Options::default();
        let [node_spacing, rank_spacing] =
            config.shoal_authored_spacing(false, fit_width.is_none());
        options.spacing.node = node_spacing.unwrap_or(options.spacing.node);
        options.spacing.rank = rank_spacing.unwrap_or(options.spacing.rank);
        options.routing = shoal::RoutingStyle::Polyline;
        if let Some(width) = fit_width {
            options.width_policy = shoal::WidthPolicy::FitWidth(
                shoal::FitWidthOptions::new((width - 2.0 * viewbox_padding).max(1.0))
                    .with_host_width(width),
            );
        }
        let solved = shoal::layout_geometry_arena_with_control(
            &graph,
            &options,
            &mut shoal::LayoutScratch::default(),
            work,
        )
        .map_err(|error| match error {
            shoal::LayoutError::Unsupported(_) => unsupported("flowchart-shoal-layout"),
            error => work.map_shoal_error(error),
        })?;
        Ok((nodes, edges, solved))
    })?;

    paint::project(
        &nodes,
        &edges,
        &solved,
        &measure,
        cfg,
        model,
        canvas,
        viewbox_padding,
        meter,
        |scene| visit(scene, SceneEdgeLayers::default(), id),
    )
}

fn marker_metrics(marker: FlowEdgeMarker) -> Result<shoal::MarkerMetrics> {
    match marker {
        FlowEdgeMarker::None => Ok(shoal::MarkerMetrics::default()),
        FlowEdgeMarker::Point => Ok(shoal::MarkerMetrics {
            length: MARKER_SIZE,
            width: MARKER_SIZE,
        }),
        _ => Err(unsupported("flowchart-edge-marker")),
    }
}

fn measure_label(
    measure: &LabelMeasure<'_>,
    source: &str,
    kind: Option<&str>,
    wrap_width: f64,
) -> Result<Label> {
    if kind == Some("markdown") {
        return Err(unsupported("flowchart-rich-label"));
    }
    measure.label(source, Some(wrap_width))
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::{
        MermaidConfig, OperationControl,
        families::flowchart::FlowchartModel as LegacyFlowchartModel,
        presentation::PresentationConfig, resources::InputResourcePolicy,
    };
    use merman_render_core::{
        config::UNBALANCED_CSS_SENTINEL,
        resources::{RenderResourcePolicy, ResourceLimitId},
        text::DeterministicTextMeasurer,
    };
    use serde_json::json;

    fn metadata_with_theme_css(theme_css: &str) -> PresentationMetadata {
        let effective_config = PresentationConfig::from_config_controlled(
            MermaidConfig::from_value(json!({
                "htmlLabels": false,
                "flowchart": { "htmlLabels": false },
                "themeCSS": theme_css,
            })),
            &InputResourcePolicy::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        PresentationMetadata {
            diagram_type: "flowchart-v2".to_owned(),
            title: None,
            config: MermaidConfig::empty_object(),
            effective_config,
        }
    }

    #[test]
    fn lean_flowchart_theme_css_admission_meters_work_and_enforces_uniform_sentinel() {
        let legacy: LegacyFlowchartModel = serde_json::from_value(json!({
            "keyword": "flowchart",
            "nodes": [],
            "edges": [],
        }))
        .unwrap();
        let context = FlowchartRenderContext::from_model(&legacy);
        let model = FlowchartModel::from(legacy);
        let measurer = DeterministicTextMeasurer::default();
        let id = SvgId::new("lean-flow").unwrap();

        let big_blank = " ".repeat(4096);
        let blank_meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default()));
        let blank_err = with_compact_scene(
            &model,
            &context,
            &metadata_with_theme_css(&big_blank),
            &measurer,
            id,
            &blank_meter,
            None,
            8.0,
            None,
            false,
            |_, _, _| -> Result<()> { panic!("empty model should not visit scene") },
        )
        .expect_err("empty model rejects after themeCSS admission");
        assert!(matches!(
            blank_err,
            Error::UnsupportedSvgOutputProfile {
                profile: SvgOutputProfile::NativeCompact,
                reason: "flowchart-requires-flat-nonempty-graph",
            }
        ));
        assert_eq!(blank_meter.used(), 1 + 4096usize.div_ceil(32));

        let tight_meter = Arc::new(OperationWorkMeter::new(
            RenderResourcePolicy::default()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 16)
                .unwrap(),
        ));
        let budget_err = with_compact_scene(
            &model,
            &context,
            &metadata_with_theme_css(&big_blank),
            &measurer,
            id,
            &tight_meter,
            None,
            8.0,
            None,
            false,
            |_, _, _| -> Result<()> { panic!("tight work budget must fail before scene") },
        );
        assert!(matches!(budget_err, Err(Error::ResourceLimitExceeded(_))));

        let sentinel_meter = Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default()));
        let sentinel_err = with_compact_scene(
            &model,
            &context,
            &metadata_with_theme_css(UNBALANCED_CSS_SENTINEL),
            &measurer,
            id,
            &sentinel_meter,
            None,
            8.0,
            None,
            false,
            |_, _, _| -> Result<()> { panic!("empty model should not visit scene") },
        )
        .expect_err("sentinel must be admitted uniformly before model validation");
        assert!(matches!(
            sentinel_err,
            Error::UnsupportedSvgOutputProfile {
                profile: SvgOutputProfile::NativeCompact,
                reason: "flowchart-requires-flat-nonempty-graph",
            }
        ));
        assert!(sentinel_meter.used() > 0);

        let untrusted_err = with_compact_scene(
            &model,
            &context,
            &metadata_with_theme_css(".node { fill: red; }"),
            &measurer,
            id,
            &Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default())),
            None,
            8.0,
            None,
            false,
            |_, _, _| -> Result<()> { panic!("untrusted CSS must fail") },
        );
        assert!(matches!(untrusted_err, Err(Error::UntrustedThemeCss)));

        let trusted_err = with_compact_scene(
            &model,
            &context,
            &metadata_with_theme_css(".node { fill: red; }"),
            &measurer,
            id,
            &Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default())),
            None,
            8.0,
            None,
            true,
            |_, _, _| -> Result<()> { panic!("trusted authored CSS must request fallback") },
        );
        assert!(matches!(
            trusted_err,
            Err(Error::UnsupportedSvgOutputProfile {
                profile: SvgOutputProfile::NativeCompact,
                reason: "flowchart-authored-css",
            })
        ));
    }
}
