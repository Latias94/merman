use super::*;
use merman_core::{MermaidEngine, ParseOptions};
use merman_render_flow::node_inventory::FlowchartPreparedNodes;

#[cfg(feature = "layout-shoal")]
#[test]
fn flowchart_indexed_and_authored_inputs_share_layout_and_admission() {
    use merman_model::resources::{InputResourcePolicy, model_complexity_from_presentation};

    let engine = MermaidEngine::new().with_site_config(
        merman_core::presentation::SourcePresentationConfig::from_value(
            serde_json::json!({"layout": "shoal", "htmlLabels": false}),
        ),
    );
    for source in [
        "flowchart LR
A_B --> C
A --> B_C
A e1@--> B
A --> B",
        "flowchart TD
subgraph S[Group]
A --> B
end
S@{ view: collapsed }
B --> C",
        "flowchart LR
subgraph S[Group]
A[Read]:::ok -->|go| B[Check]
end
B --> C
classDef ok fill:#ccc",
    ] {
        let indexed = engine
            .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
            .unwrap()
            .unwrap()
            .into_presentation();
        let (metadata, model, context) = indexed.clone().into_parts();
        let pure = merman_model::resources::model_complexity_from_render_model(&model);
        assert_eq!(indexed.model_complexity(), pure);
        if source.contains("view: collapsed") {
            assert!(indexed.retained_render_context_bytes() > 0);
            assert_eq!(
                model_complexity_from_presentation(&indexed).text_bytes,
                pure.text_bytes + indexed.retained_render_context_bytes()
            );
        }
        let authored = PresentationDiagram::try_from_frozen(
            metadata,
            model,
            context,
            &InputResourcePolicy::default(),
            &merman_model::OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        assert!(
            indexed
                .render_graph()
                .unwrap()
                .indexed_endpoints()
                .is_some()
        );
        assert!(
            authored
                .render_graph()
                .unwrap()
                .indexed_endpoints()
                .is_none()
        );
        let capture = |parsed: &PresentationDiagram| {
            let session = crate::environment::RenderEnvironment::deterministic()
                .begin_session()
                .unwrap();
            let work = Arc::clone(session.work_meter());
            let artifact = prepare(parsed, &LayoutOptions::default(), session).unwrap();
            (
                model_complexity_from_presentation(parsed),
                work.used(),
                work.prepared_text_retained_bytes_peak(),
                artifact.layout_json().unwrap(),
                artifact.layout_geometry_json().unwrap(),
                #[cfg(feature = "parity-svg")]
                artifact
                    .render_svg(&Default::default(), &Default::default())
                    .unwrap()
                    .svg()
                    .to_owned(),
            )
        };
        assert_eq!(capture(&indexed), capture(&authored), "{source}");
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn mutated_flowchart_rows_fall_back_to_authored_endpoint_resolution() {
    use merman_model::resources::InputResourcePolicy;
    let parsed = MermaidEngine::new()
        .with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(
                serde_json::json!({"layout": "shoal", "htmlLabels": false}),
            ),
        )
        .parse_diagram_for_render_model_sync("flowchart LR\nA --> B --> C", ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let policy = InputResourcePolicy::default();
    let control = merman_model::OperationControl::new();
    let capture = |diagram: &PresentationDiagram| {
        let session = crate::environment::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap();
        let artifact = prepare(diagram, &LayoutOptions::default(), session).unwrap();
        (
            artifact.layout_json().unwrap(),
            artifact.layout_geometry_json().unwrap(),
        )
    };
    let source = parsed.render_graph().unwrap();
    assert!(source.indexed_endpoints().is_some());
    for case in ["reordered", "appended", "out of bounds"] {
        let mut graph = source.clone();
        assert!(graph.indexed_endpoints().is_none());
        match case {
            "reordered" => graph.nodes.swap(0, 1),
            "appended" => {
                let mut edge = graph.edges[0].clone();
                edge.id = "extra".into();
                graph.edges.push(edge);
            }
            _ => {
                graph.nodes.pop();
                graph.vertex_calls.pop();
                graph.edges[1].to = "A".into();
            }
        }
        let checked = PresentationDiagram::try_from_render_graph(
            parsed.metadata().clone(),
            graph.clone(),
            parsed
                .render_context()
                .flowchart_render_context()
                .unwrap()
                .clone(),
            &policy,
            &control,
        )
        .unwrap()
        .unwrap();
        assert!(
            checked
                .render_graph()
                .unwrap()
                .indexed_endpoints()
                .is_none()
        );
        let authored = PresentationDiagram::try_from_frozen(
            parsed.metadata().clone(),
            RenderSemanticModel::Flowchart(graph.into()),
            parsed.render_context().clone(),
            &policy,
            &control,
        )
        .unwrap()
        .unwrap();
        assert_eq!(capture(&checked), capture(&authored), "{case}");
    }
}

#[test]
fn flowchart_layout_only_preserves_geometry_and_preparation_admission() {
    use crate::resources::{RenderResourcePolicy, ResourceLimitId};

    let source = "\
flowchart LR
  subgraph Group[Review queue]
    A[Open] -->|submit| B[Review]
  end
  B --> C[Done]
  style B width:220px,height:90px
  classDef default font-size:18px,stroke-width:3px
  classDef cluster fill:#eee,stroke:#000
";
    let policy = RenderResourcePolicy::unbounded_for_trusted_input();
    let mut engine = MermaidEngine::new();
    if !cfg!(any(feature = "layout-dagre", feature = "layout-elk")) {
        engine = engine.with_site_config(
            merman_core::presentation::SourcePresentationConfig::from_value(
                serde_json::json!({"layout": "shoal"}),
            ),
        );
    }
    let parsed = engine
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let options = LayoutOptions::default();
    let render_session = crate::environment::RenderEnvironment::deterministic()
        .with_resource_policy(policy)
        .begin_session()
        .unwrap();
    let paint_before_render = FlowchartPreparedNodes::paint_table_entries_built();
    let render_work = Arc::clone(render_session.work_meter());
    let reference = prepare(&parsed, &options, render_session).unwrap();
    let paint_after_render = FlowchartPreparedNodes::paint_table_entries_built();
    assert_eq!(paint_after_render - paint_before_render, 4);
    let layout_session = || {
        crate::environment::RenderEnvironment::deterministic()
            .with_resource_policy(policy)
            .begin_session()
            .unwrap()
    };
    let session = layout_session();
    let layout_work = Arc::clone(session.work_meter());
    let layout = prepare_layout(&parsed, &options, session).unwrap();
    let BuiltinFamilyArtifact::Flowchart(flowchart) = &layout.0.family else {
        panic!("expected Flowchart family artifact");
    };
    assert!(!flowchart.paint.has_node_paint());
    assert_eq!(
        FlowchartPreparedNodes::paint_table_entries_built(),
        paint_after_render,
    );
    assert_eq!(
        layout.layout_json().unwrap(),
        reference.layout_json().unwrap()
    );
    assert_eq!(
        layout.layout_geometry_json().unwrap(),
        reference.layout_geometry_json().unwrap(),
    );
    assert_eq!(layout_work.used(), render_work.used());
    assert_eq!(
        layout_work.prepared_text_retained_bytes_peak(),
        render_work.prepared_text_retained_bytes_peak(),
    );

    for (id, required) in [
        (ResourceLimitId::MaxLayoutWorkUnits, render_work.used()),
        (
            ResourceLimitId::MaxPreparedTextRetainedBytes,
            render_work.prepared_text_retained_bytes_peak(),
        ),
    ] {
        let limited_session = || {
            crate::environment::RenderEnvironment::deterministic()
                .with_resource_policy(policy.with_limit(id, required - 1).unwrap())
                .begin_session()
                .unwrap()
        };
        let Err(Error::ResourceLimitExceeded(reference)) =
            prepare(&parsed, &options, limited_session())
        else {
            panic!("expected render preparation to exceed {id:?}");
        };
        let Err(Error::ResourceLimitExceeded(layout)) =
            prepare_layout(&parsed, &options, limited_session())
        else {
            panic!("expected layout preparation to exceed {id:?}");
        };
        assert_eq!(layout, reference);
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
fn shoal_svg_preparation_defers_layout_edge_materialization() {
    let source = "\
---
config:
  layout: shoal
---
flowchart LR
subgraph One[Hidden group]
  A --> B
end
C enter@-->|enter| A
One@{ view: collapsed }
";
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let session = || {
        crate::environment::RenderEnvironment::deterministic()
            .begin_session()
            .unwrap()
    };
    let options = LayoutOptions::default();
    let render = prepare(&parsed, &options, session()).unwrap();
    let BuiltinFamilyArtifact::Flowchart(flowchart) = &render.family else {
        panic!("expected Flowchart family artifact");
    };
    let layout = flowchart.pair().layout();
    assert!(layout.edges.is_empty());
    assert_eq!(layout.edge_owners.len(), 1);

    let public_layout = prepare_layout(&parsed, &options, session()).unwrap();
    let mut from_render = Vec::new();
    let mut from_layout = Vec::new();
    render
        .write_layout_geometry_json(&mut from_render, false)
        .unwrap();
    public_layout
        .write_layout_geometry_json(&mut from_layout, false)
        .unwrap();
    assert_eq!(from_render, from_layout);
    let snapshot: serde_json::Value = serde_json::from_slice(&from_render).unwrap();
    let edge = &snapshot["layout"]["FlowchartV2"]["edges"][0];
    assert_eq!(edge["id"], "enter");
    assert_eq!(edge["from"], "C");
    assert_eq!(edge["to"], "One");
}

#[cfg(feature = "layout-shoal")]
#[cfg(feature = "parity-svg")]
mod title_fixtures;

#[cfg(feature = "layout-shoal")]
#[cfg(feature = "parity-svg")]
fn render_struck_title(
    source: &str,
    group: &str,
    theme: Option<&[u8]>,
    canvas: Option<crate::theme::Color>,
) -> RenderedFamilySvg {
    use crate::graph_layout::RouteContract;
    use crate::theme::{NativeTheme, ThemeCompiler};

    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let environment = crate::environment::RenderEnvironment::deterministic();
    let session = if let Some(theme) = theme {
        let theme = ThemeCompiler::new().compile_json(theme, None).unwrap();
        environment.begin_session_with_native_theme(NativeTheme::new(theme))
    } else {
        environment.begin_session()
    }
    .unwrap();
    let session = match canvas {
        Some(canvas) => session.with_canvas_background(canvas),
        None => session,
    };
    let mut artifact = prepare(&parsed, &LayoutOptions::default(), session).unwrap();
    let flowchart = match &mut artifact.family {
        BuiltinFamilyArtifact::Flowchart(flowchart) => flowchart,
        #[cfg(feature = "diagram-agentflow")]
        BuiltinFamilyArtifact::Agentflow { flow, .. } => flow,
        _ => panic!("expected a Flowchart layout"),
    };
    let RouteContract::CanonicalAxis(routes) = &mut flowchart.pair.layout.route_contract else {
        panic!("expected Shoal axes");
    };
    // Mark the solver's unavoidable-title result at the paint boundary.
    Arc::get_mut(routes)
        .unwrap()
        .struck_group_titles
        .insert(group.to_owned());
    artifact
        .render_svg(&Default::default(), &Default::default())
        .unwrap()
}

#[cfg(feature = "layout-shoal")]
#[cfg(feature = "parity-svg")]
fn assert_struck_title_overlay<'a>(
    doc: &'a roxmltree::Document<'a>,
    fill: &str,
) -> (roxmltree::Node<'a, 'a>, roxmltree::Node<'a, 'a>) {
    let mut titles = doc
        .descendants()
        .filter(|node| node.attribute("data-merman-title-struck") == Some("true"));
    let title = titles.next().expect("halo overlay");
    assert!(titles.next().is_none());
    assert_eq!(title.attribute("paint-order"), Some("stroke"));
    assert_eq!(title.attribute("stroke"), Some(fill));
    assert_eq!(title.attribute("stroke-width"), Some("5"));
    let id = title.attribute("data-merman-cluster-title-for").unwrap();
    let mut groups = doc
        .descendants()
        .filter(|node| node.attribute("id") == Some(id));
    let group = groups.next().unwrap();
    assert!(groups.next().is_none());
    assert_eq!(group.attribute("data-et"), Some("cluster"));
    assert_eq!(group.attribute("data-id"), Some("G"));
    let outline = group
        .children()
        .find(|node| node.has_tag_name("rect"))
        .unwrap();
    let edge = doc
        .descendants()
        .find(|node| {
            node.attribute("data-et") == Some("edge") && node.attribute("data-id") == Some("trunk")
        })
        .unwrap();
    assert!(outline.range().start < edge.range().start && edge.range().start < title.range().start);
    assert!(title.descendants().any(|node| node.has_tag_name("text")));
    (title, outline)
}

#[cfg(feature = "layout-shoal")]
#[test]
#[cfg(feature = "parity-svg")]
fn shoal_unavoidable_title_halo_uses_the_composite_fill_in_svg_and_resvg() {
    for (keyword, group_keyword) in [
        ("flowchart", "subgraph"),
        #[cfg(feature = "diagram-agentflow")]
        ("agentflow-beta", "flow"),
    ] {
        for html in [false, true] {
            let source = title_fixtures::nested_title(keyword, group_keyword, html, true);
            let rendered =
                render_struck_title(&source, "G", Some(title_fixtures::PAPER_FLAT), None);
            let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
            let (title, _) = assert_struck_title_overlay(&doc, "#7F0080");
            let foreign = title
                .descendants()
                .find(|node| node.has_tag_name("foreignObject"));
            assert_eq!(foreign.is_some(), html);
            assert_eq!(
                title.descendants().any(|node| node.has_tag_name("switch")),
                html
            );
            if let Some(foreign) = foreign {
                let span = foreign
                    .descendants()
                    .find(|node| node.attribute("class") == Some("nodeLabel"))
                    .unwrap();
                assert!(
                    span.attribute("style")
                        .unwrap()
                        .contains("-webkit-text-stroke:5px #7F0080")
                );
            }
            let finalized = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
            let doc = roxmltree::Document::parse(finalized.svg().as_str()).unwrap();
            let (title, _) = assert_struck_title_overlay(&doc, "#7F0080");
            assert!(
                !title
                    .descendants()
                    .any(|node| node.has_tag_name("switch") || node.has_tag_name("foreignObject"))
            );
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
#[cfg(feature = "parity-svg")]
fn shoal_unavoidable_title_halo_matches_the_compatibility_cluster_fill() {
    for (keyword, group_keyword, fill) in [
        ("flowchart", "subgraph", "#F9F9FB"),
        #[cfg(feature = "diagram-agentflow")]
        ("agentflow-beta", "flow", "#EEF2FF"),
    ] {
        let source = title_fixtures::nested_title(keyword, group_keyword, false, false);
        let rendered = render_struck_title(&source, "G", None, None);
        let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
        let (_, outline) = assert_struck_title_overlay(&doc, fill);
        assert!(
            outline
                .attribute("style")
                .unwrap()
                .split(';')
                .filter_map(|decl| decl.split_once(':'))
                .any(|(property, value)| property == "fill" && value == fill)
        );
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
#[cfg(feature = "parity-svg")]
fn shoal_translucent_title_halo_samples_the_effective_canvas() {
    use crate::theme::Color;

    const SOURCE: &str = r##"---
config:
  layout: shoal
  htmlLabels: false
  themeVariables:
    background: "#FFFFFF"
---
flowchart TB
subgraph G[Review queue]
  A[Short]
end
Outside trunk@--> A
style G fill:#FF000080
"##;
    const GRADIENT: &[u8] = br##"{
        "schema_version":2,"extends":"studio","form":{"elevation":"flat"},
        "roles":{"canvas":{"kind":"linear_gradient","angle_deg":30,"stops":[
            {"offset":0,"color":"#000000"},{"offset":1,"color":"#FFFFFF"}
        ]}}
    }"##;
    let black = Color::rgb(0, 0, 0);
    for (theme, host, halo) in [
        (None, None, Some("#FF7F7F")),
        (None, Some(black), Some("#800000")),
        (None, Some(Color::TRANSPARENT), None),
        (Some(GRADIENT), None, None),
        (Some(GRADIENT), Some(black), Some("#800000")),
    ] {
        let rendered = render_struck_title(SOURCE, "G", theme, host);
        let doc = roxmltree::Document::parse(rendered.svg()).unwrap();
        assert_eq!(
            doc.descendants().any(|node| {
                node.has_tag_name("linearGradient")
                    && node
                        .attribute("id")
                        .is_some_and(|id| id.ends_with("-merman-canvas-base"))
            }),
            theme.is_some() && host.is_none()
        );
        if let Some(halo) = halo {
            assert_struck_title_overlay(&doc, halo);
        } else {
            let title = doc
                .descendants()
                .find(|node| node.has_attribute("data-merman-cluster-title-for"))
                .expect("title overlay");
            assert_eq!(title.attribute("stroke"), None);
            assert!(title.descendants().any(|node| node.has_tag_name("text")));
        }
    }
}

#[cfg(feature = "layout-shoal")]
#[test]
#[cfg(feature = "parity-svg")]
fn shoal_unavoidable_dark_title_halo_preserves_authored_text_color_in_resvg() {
    let rendered = render_struck_title(
        title_fixtures::DARK_CLUSTER,
        "prod",
        Some(title_fixtures::STUDIO),
        None,
    );
    let finalized = rendered.finalize_resvg(&SvgPipeline::resvg_safe()).unwrap();
    let doc = roxmltree::Document::parse(finalized.svg().as_str()).unwrap();
    let title = doc
        .descendants()
        .find(|node| node.attribute("data-merman-title-struck") == Some("true"))
        .unwrap();
    assert!(
        !title
            .descendants()
            .any(|node| node.has_tag_name("switch") || node.has_tag_name("foreignObject"))
    );
    let text = title
        .descendants()
        .find(|node| node.has_tag_name("text"))
        .expect("native title fallback");
    assert!(
        text.attribute("style")
            .unwrap()
            .contains("fill:#ffffff !important")
    );
}
