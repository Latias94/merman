use crate::svg::parity::SvgExecution;
use crate::svg::parity::flowchart as flow;

use super::svg_emit::test_support::FlowchartSvgModelRequest;
use crate::svg::{SvgDebugOptions, SvgRenderOptions};
use merman_render_flow::svg::test_support::{
    FlowchartRenderCtx, advance_cluster_rough_geometry, advance_node_rough_geometry,
    render_flowchart_cluster, render_flowchart_node, with_flowchart_paint_context,
};

fn declaration(shape: &str) -> String {
    match shape {
        "iconCircle" => "icon: \"fa:fa-user\", form: circle".to_string(),
        "iconSquare" => "icon: \"fa:fa-user\", form: square".to_string(),
        "iconRounded" => "icon: \"fa:fa-user\", form: rounded".to_string(),
        "icon" => "icon: \"fa:fa-user\"".to_string(),
        "imageSquare" => "img: \"https://example.com/a.png\"".to_string(),
        "roundedRect" => "shape: rounded".to_string(),
        _ => format!("shape: {shape}"),
    }
}

fn with_context<T>(
    look: &str,
    seed: i64,
    shape: &str,
    tiny_svg_budget: bool,
    consume: impl FnOnce(&FlowchartRenderCtx<'_>) -> crate::Result<T>,
) -> T {
    let source = format!(
        "flowchart LR\nsubgraph S[Outer]\n A@{{ {}, label: \"Test\" }}\nend\n",
        declaration(shape)
    );
    let parsed = merman_core::MermaidEngine::new()
        .with_site_config(merman_core::presentation::SourcePresentationConfig::from_value(
            serde_json::json!({"look":look,"handDrawnSeed":seed,"flowchart":{"htmlLabels":false}}),
        ))
        .parse_diagram_for_render_model_sync(&source, merman_core::ParseOptions::strict())
        .unwrap()

        .unwrap().into_presentation();
    let render_context = parsed
        .render_context()
        .flowchart_render_context()
        .unwrap()
        .clone();
    let (metadata, semantic, _) = parsed.into_parts();
    let merman_model::presentation::RenderSemanticModel::Flowchart(model) = semantic else {
        panic!("Flowchart")
    };
    let model = merman_model::families::flowchart::render_graph::RenderGraph::from(model);
    let layout = crate::model::FlowchartLayout {
        shape_geometries: Vec::new(),
        nodes: vec![crate::model::LayoutNode {
            id: "A".into(),
            x: 100.0,
            y: 100.0,
            width: 120.0,
            height: 80.0,
            is_cluster: false,
            label_width: Some(32.0),
            label_height: Some(16.0),
        }],
        clusters: vec![crate::model::LayoutCluster {
            id: "S".into(),
            x: 100.0,
            y: 100.0,
            width: 180.0,
            height: 150.0,
            diff: 0.0,
            offset_y: 0.0,
            title: "Outer".into(),
            title_label: crate::model::LayoutLabel {
                x: 100.0,
                y: 40.0,
                width: 50.0,
                height: 16.0,
            },
            requested_dir: None,
            effective_dir: "LR".into(),
            padding: 15.0,
            title_margin_top: 0.0,
            title_margin_bottom: 0.0,
        }],
        edges: vec![],
        edge_owners: Default::default(),
        bounds: None,
        dom_node_order_by_root: std::collections::HashMap::from([("S".into(), vec!["A".into()])]),
        route_contract: crate::graph_layout::RouteContract::DagreParity,
        placement: Default::default(),
        uses_elk_adapter_dom: false,
    };
    let resources = if tiny_svg_budget {
        crate::resources::RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(crate::resources::ResourceLimitId::MaxSvgBytes, 1)
            .unwrap()
    } else {
        crate::resources::RenderResourcePolicy::unbounded_for_trusted_input()
    };
    let session = crate::environment::RenderEnvironment::deterministic()
        .with_runtime_policy(
            merman_model::runtime::RuntimePolicy::deterministic().with_fixed_seed(0),
        )
        .with_resource_policy(resources)
        .begin_session()
        .unwrap();
    let options = SvgRenderOptions {
        diagram_id: Some("rough-prefix".into()),
        ..Default::default()
    };
    let debug = SvgDebugOptions::default();
    let execution = SvgExecution::unthemed_for_test(
        &options,
        &debug,
        &session,
        crate::DiagramFamilyId::FLOWCHART,
    )
    .unwrap();
    let sidecar = crate::flowchart::FlowchartSvgLabelSidecar::default();
    let theme =
        crate::flowchart::FlowchartPreparedTheme::resolve(&metadata.effective_config, None, None);
    let render_config = flow::render_config::prepare_flowchart_render_config(
        &model,
        &metadata.effective_config,
        &theme.compatibility,
        false,
        sidecar.base_typography(),
    );
    let edge_style_plan = crate::test_support::prepare_flowchart_edge_style_plan(
        &model,
        &metadata.effective_config,
        false,
        execution.work_meter(),
    )
    .unwrap()
    .with_resolved_stroke_widths(&model, &theme.compatibility, execution.work_meter())
    .unwrap()
    .with_typography_work_meter(std::sync::Arc::clone(session.work_meter()));
    edge_style_plan
        .bind_terminal_typography(&render_config.text_style, false)
        .unwrap();
    let prepared_nodes = flow::node_inventory::FlowchartPreparedNodes::prepare(
        &model,
        &render_context,
        &crate::flowchart::FlowchartClassDefinitions::new(&model.class_defs),
        layout.node_layout_view(),
        &sidecar,
        &metadata.effective_config,
        &theme,
        &render_config,
        session.work_meter(),
        true,
    )
    .unwrap();
    with_flowchart_paint_context(
        FlowchartSvgModelRequest {
            render_config: &render_config,
            prepared_theme: &theme,
            prepared_nodes: &prepared_nodes,
            layout: &layout,
            swimlane_layout: None,
            model: &model,
            render_context: &render_context,
            effective_config: &metadata.effective_config,
            diagram_type: &metadata.diagram_type,
            diagram_title: None,
            svg_label_sidecar: &sidecar,

            edge_style_plan: &edge_style_plan,
        }
        .into(),
        &flow::svg_services(&execution),
        |ctx, _, _| consume(ctx),
    )
    .unwrap()
}

fn next_rough_path(ctx: &FlowchartRenderCtx<'_>) -> String {
    merman_render_core::rough_svg::paths::roughjs_hand_drawn_stroke_path_for_svg_path(
        "M0 0 L31 17 L60 4",
        0.7,
        ctx.work_meter,
        &ctx.hand_drawn_seed,
    )
    .unwrap()
}

const SHAPES: &[&str] = &[
    "anchor",
    "bang",
    "browser",
    "bow-rect",
    "brace",
    "brace-r",
    "braces",
    "bucket",
    "choice",
    "circle",
    "cloud",
    "console",
    "cross-circ",
    "curv-trap",
    "cylinder",
    "datastore",
    "delay",
    "diamond",
    "folder",
    "div-rect",
    "doc",
    "doublecircle",
    "f-circ",
    "fork",
    "fr-circ",
    "hexagon",
    "h-cyl",
    "hourglass",
    "icon",
    "iconCircle",
    "iconRounded",
    "iconSquare",
    "imageSquare",
    "inv-trapezoid",
    "lean-l",
    "lean-r",
    "bolt",
    "lin-cyl",
    "lin-doc",
    "manual-file",
    "manual-input",
    "notch-pent",
    "notch-rect",
    "note",
    "odd",
    "paper-tape",
    "person",
    "rect",
    "roundedRect",
    "lin-rect",
    "sm-circ",
    "docs",
    "st-rect",
    "stadium",
    "subroutine",
    "tag-doc",
    "tag-rect",
    "text",
    "trapezoid",
    "tri",
    "win-pane",
];

#[test]
fn hand_drawn_subroutine_draws_hatching_and_side_rules_before_the_label() {
    with_context("handDrawn", 42, "subroutine", false, |ctx| {
        let mut svg = String::new();
        render_flowchart_node(
            &mut svg,
            ctx,
            "A",
            0.0,
            0.0,
            crate::svg::parity::timing::RenderTiming::disabled(),
            &mut Default::default(),
            &mut String::new(),
        )?;
        let doc = crate::xml_dom::Document::parse(&svg).unwrap();
        let node = doc.root_element();
        let children: Vec<_> = node.children().filter(|child| child.is_element()).collect();
        let [frame, right, left, label] = children[..] else {
            panic!("expected a frame, two side rules, and the label");
        };
        assert_eq!(frame.attribute("class"), Some("basic label-container"));
        assert_eq!(
            frame.children().filter(|child| child.is_element()).count(),
            2
        );
        for group in [frame, right, left] {
            for path in group.children().filter(|child| child.is_element()) {
                assert!(path.has_tag_name("path"));
                assert_eq!(path.attribute("fill"), Some("none"));
                assert!(path.attribute("d").is_some_and(|d| !d.is_empty()));
            }
        }
        assert_eq!(
            right.children().filter(|child| child.is_element()).count(),
            1
        );
        assert_eq!(
            left.children().filter(|child| child.is_element()).count(),
            1
        );
        assert_eq!(label.attribute("class"), Some("label"));
        Ok(())
    });
}

#[test]
fn math_only_shape_prefix_keeps_the_next_actual_rough_path() {
    for look in ["classic", "handDrawn"] {
        for seed in [-1, 0, 4_294_967_296, 7] {
            for shape in SHAPES {
                let actual = with_context(look, seed, shape, false, |ctx| {
                    let mut svg = String::new();
                    render_flowchart_node(
                        &mut svg,
                        ctx,
                        "A",
                        0.0,
                        0.0,
                        crate::svg::parity::timing::RenderTiming::disabled(),
                        &mut Default::default(),
                        &mut String::new(),
                    )?;
                    assert!(svg.contains("data-id=\"A\""));
                    assert!(!svg.contains("NaN"), "{look} {seed} {shape}");
                    assert!(!svg.contains("Infinity"), "{look} {seed} {shape}");
                    Ok(next_rough_path(ctx))
                });
                let query = with_context(look, seed, shape, true, |ctx| {
                    advance_node_rough_geometry(ctx, "A")?;
                    assert_eq!(
                        ctx.work_meter.projected_svg_bytes(),
                        0,
                        "{look} {seed} {shape}"
                    );
                    assert!(
                        ctx.document_ids.get().is_none(),
                        "query must not project document IDs"
                    );
                    Ok(next_rough_path(ctx))
                });
                assert_eq!(query, actual, "{look} {seed} {shape}");
            }
        }
    }
}

#[test]
fn math_only_cluster_prefix_keeps_the_next_actual_rough_path() {
    for look in ["classic", "handDrawn"] {
        for seed in [-1, 0, 4_294_967_296, 7] {
            let actual = with_context(look, seed, "rect", false, |ctx| {
                let mut svg = String::new();
                render_flowchart_cluster(&mut svg, ctx, &ctx.layout.clusters[0], 17.0, 23.0)?;
                assert!(svg.contains("data-et=\"cluster\""));
                Ok(next_rough_path(ctx))
            });
            let query = with_context(look, seed, "rect", true, |ctx| {
                advance_cluster_rough_geometry(ctx, &ctx.layout.clusters[0], 17.0, 23.0)?;
                assert_eq!(ctx.work_meter.projected_svg_bytes(), 0);
                assert!(ctx.document_ids.get().is_none());
                Ok(next_rough_path(ctx))
            });
            assert_eq!(query, actual, "{look} {seed}");
        }
    }
}

#[test]
fn classic_no_label_prefix_really_advances_the_shared_math_random_stream() {
    let initial = with_context("classic", 4_294_967_296, "anchor", true, |ctx| {
        Ok(next_rough_path(ctx))
    });
    let advanced = with_context("classic", 4_294_967_296, "anchor", true, |ctx| {
        advance_node_rough_geometry(ctx, "A")?;
        Ok(next_rough_path(ctx))
    });
    assert_ne!(
        initial, advanced,
        "the sentinel observes the operation-owned stream"
    );
}
