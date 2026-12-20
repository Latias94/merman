use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use merman_model::{
    MermaidConfig, OperationControl,
    families::agentflow::AgentflowDiagramRenderModel,
    family::DiagramFamilyId,
    presentation::{FrozenPresentationConfigParts, PresentationConfig, PresentationMetadata},
    resources::InputResourcePolicy,
    runtime::RuntimePolicy,
};
#[cfg(feature = "layout-dagre")]
use merman_render_core::paint_scene::draw_list::DRAW_LIST_SCHEMA_VERSION;
#[cfg(any(feature = "layout-dagre", feature = "layout-shoal-flat"))]
use merman_render_core::paint_scene::draw_list::DrawColor;
use merman_render_core::{
    LayoutCluster, LayoutEdge, LayoutNode,
    paint_scene::draw_list::{DrawItem, DrawList, DrawPath, DrawPathCommand, DrawRole},
    resources::RenderResourcePolicy,
    root_svg::RootViewportContext,
    svg_output::timing::RenderTiming,
    text::DeterministicTextMeasurer,
};
use merman_theme_contract::v2::FamilyTheme;
#[cfg(any(feature = "layout-dagre", feature = "layout-shoal-flat"))]
use merman_theme_contract::v2::{BuiltinPreset, EdgeLabelBackground, Elevation, ThemeCompiler};
use quick_xml::{
    Reader, XmlVersion,
    events::{BytesStart, Event},
};
use serde_json::{Value, json};

use super::*;
use crate::{
    node_inventory::FlowchartNodeLayoutView,
    preparation::FlowchartPreparation,
    projection::{FlowchartEdgeOwners, FlowchartRenderModelRef},
    svg::{FlowchartSvgLayout, render_parity},
};

#[derive(Clone, Copy)]
enum Backend {
    #[cfg(feature = "layout-dagre")]
    Dagre,
    #[cfg(feature = "layout-elk")]
    Elk,
    #[cfg(feature = "layout-shoal-flat")]
    Shoal { struck_title: bool },
}

struct Layout {
    nodes: Vec<LayoutNode>,
    edges: Vec<LayoutEdge>,
    owners: FlowchartEdgeOwners,
    clusters: Vec<LayoutCluster>,
    order: HashMap<String, Vec<String>>,
    backend: Backend,
    #[cfg(feature = "layout-shoal-flat")]
    axis: Option<crate::graph::AxisRoutes>,
}

impl Layout {
    fn route(&self) -> FlowchartSvgRoute<'_> {
        match self.backend {
            #[cfg(feature = "layout-dagre")]
            Backend::Dagre => FlowchartSvgRoute::DagreParity,
            #[cfg(feature = "layout-elk")]
            Backend::Elk => FlowchartSvgRoute::ElkParity,
            #[cfg(feature = "layout-shoal-flat")]
            Backend::Shoal { .. } => FlowchartSvgRoute::CanonicalAxis(self.axis.as_ref().unwrap()),
        }
    }

    fn view(&self) -> FlowchartNodeLayoutView<'_> {
        let route = self.route();
        FlowchartNodeLayoutView::Flowchart {
            nodes: &self.nodes,
            clusters: &self.clusters,
            dom_node_order_by_root: &self.order,
            edge_owners: &self.owners,
            solved_parents: route.group_parents(),
            dom: route.dom(),
            uses_projected_edges: route.uses_projected_edges(),
            canonical: route.is_canonical_axis(),
        }
    }
}

fn agentflow(groups: bool) -> AgentflowDiagramRenderModel {
    serde_json::from_value(json!({
        "direction": "LR",
        "accTitle": "Agent\u{1} & Review",
        "accDescr": "Delegate\u{fffe} <work>\r\nHere ]\u{b}]> 😀 #amp;",
        "vertices": [
            { "id": "a", "label": "Read", "vertexKind": "tool" },
            { "id": "b", "label": "Review", "vertexKind": "task" },
            { "id": "c", "label": "Hidden", "vertexKind": "task" }
        ],
        "edges": [
            { "start": "a", "end": "b", "label": "result", "edgeSemantic": "sequence",
              "type": "arrow_point", "stroke": "normal" },
            { "start": "b", "end": "c", "edgeSemantic": "reference",
              "type": "arrow_open", "stroke": "dotted" }
        ],
        "subGraphs": if groups { json!([
            { "id": "expanded", "title": "Expanded", "nodes": ["a", "b"] },
            { "id": "collapsed", "title": "Collapsed", "nodes": ["c"],
              "metadata": { "view": "collapsed" } }
        ]) } else { json!([]) }
    }))
    .unwrap()
}

fn config(curve: &str) -> Value {
    json!({
        "look": "classic",
        "htmlLabels": false,
        "flowchart": { "htmlLabels": false, "curve": curve },
        "themeVariables": {
            "mainBkg": "#eff2f5", "nodeBorder": "#354575", "clusterBorder": "#aa7132",
            "flowContainerStroke": "#123456", "lineColor": "#202020"
        },
        "elk": { "lineHops": false }
    })
}

fn with_request<T>(
    backend: Backend,
    source: AgentflowDiagramRenderModel,
    values: Value,
    native_theme: Option<&FamilyTheme>,
    visit: impl FnOnce(FlowchartSvgModelRequest<'_>, &FlowchartSvgServices<'_>) -> T,
) -> T {
    let (model, render_context) = source.to_flowchart_model();
    let model = merman_model::families::flowchart::render_graph::RenderGraph::from(model);
    let control = OperationControl::new();
    let meter = Arc::new(OperationWorkMeter::new_with_control(
        RenderResourcePolicy::default(),
        control.clone(),
    ));
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    let explicit_paths = ["flowchart.curve", "themeVariables.flowContainerStroke"]
        .into_iter()
        .map(Arc::from)
        .collect::<BTreeSet<_>>();
    let config = MermaidConfig::from_value(values);
    let input_policy = InputResourcePolicy::default();
    let config = PresentationConfig::try_from_frozen_parts_controlled(
        FrozenPresentationConfigParts::new(config)
            .with_explicit_config_paths(Arc::new(explicit_paths)),
        &input_policy,
        &control,
    )
    .unwrap()
    .unwrap();
    let metadata = PresentationMetadata {
        diagram_type: "agentflow".into(),
        config: config.as_config().clone(),
        effective_config: config,
        title: source.title.clone(),
    };
    let config = &metadata.effective_config;
    let measurer = DeterministicTextMeasurer::default();
    let (layout, mut paint) = FlowchartPreparation {
        model: &model,
        render_context: &render_context,
        effective_config: config,
        native_theme,
        canvas_background: None,
        math_backend: None,
        compact_math: None,
        measurer: &measurer,
        work_meter: &meter,
        grid: false,
        swimlane: false,
        prepare_svg_labels: true,
        prepare_node_paint: true,
    }
    .prepare(
        Layout::view,
        |input, _| -> Result<Layout> {
            match backend {
                #[cfg(feature = "layout-dagre")]
                Backend::Dagre => {
                    let layout = crate::dagre::layout(
                        input.model,
                        input.render_context,
                        input.class_defs,
                        config,
                        &measurer,
                        None,
                        input.labels,
                        input.edge_style_plan,
                        Arc::clone(&meter),
                    )?;
                    Ok(Layout {
                        nodes: layout.nodes,
                        edges: layout.edges,
                        owners: layout.edge_owners,
                        clusters: layout.clusters,
                        order: layout.dom_node_order_by_root,
                        backend,
                        #[cfg(feature = "layout-shoal-flat")]
                        axis: None,
                    })
                }
                #[cfg(feature = "layout-elk")]
                Backend::Elk => {
                    let layout = crate::elk::layout(
                        input.model,
                        input.render_context,
                        input.class_defs,
                        config,
                        crate::elk::FlowchartElkLayoutExecution::new(
                            &measurer,
                            None,
                            merman_layout_elk::ElkOperationSeed::from_operation_seed(
                                operation.derive_nonzero_u64("test.agentflow.elk", 0),
                            ),
                            merman_layout_elk::Algorithm::Layered,
                            input.labels,
                            input.edge_style_plan,
                            Arc::clone(&meter),
                        ),
                    )?;
                    Ok(Layout {
                        nodes: layout.nodes,
                        edges: layout.edges,
                        owners: FlowchartEdgeOwners::new(layout.edge_keys),
                        clusters: layout.clusters,
                        order: layout.dom_node_order_by_root,
                        backend,
                        #[cfg(feature = "layout-shoal-flat")]
                        axis: None,
                    })
                }
                #[cfg(feature = "layout-shoal-flat")]
                Backend::Shoal { struck_title } => Ok(shoal_layout(
                    backend,
                    !input.model.subgraphs.is_empty(),
                    struck_title,
                )),
            }
        },
        |_| Ok(false),
    )
    .unwrap();
    let geometries = paint.take_shape_geometries();
    let request = paint
        .svg_request(
            FlowchartRenderModelRef::new(&model, &render_context),
            &metadata,
            FlowchartSvgLayout {
                nodes: &layout.nodes,
                shape_geometries: &geometries,
                edges: &layout.edges,
                edge_owners: &layout.owners,
                clusters: &layout.clusters,
                dom_node_order_by_root: &layout.order,
                route_contract: layout.route(),
            },
            None,
        )
        .unwrap();
    let diagram_id = SvgId::new("agentflow-compact-test").unwrap();
    visit(
        request,
        &FlowchartSvgServices {
            diagram_id,
            root_viewport: RootViewportContext::new(DiagramFamilyId::AGENTFLOW, diagram_id),
            operation: &operation,
            work_meter: &meter,
            render_seed: operation.seed(),
            timing: RenderTiming::disabled(),
            measurer: &measurer,
            math_renderer: None,
            icon_registry: None,
            defer_palette_stylesheet: true,
            native_canvas: None,
            canvas_background: None,
            native_family_theme: native_theme,
            edge_trace: None,
        },
    )
}

fn draw_list(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
) -> DrawList {
    with_native_compact_scene(
        request,
        services,
        true,
        true,
        false,
        NativeMathFallbackPolicy::Strict,
        |scene, layers, _| {
            DrawList::from_paint_scene("agentflow", scene, layers, services.work_meter)
        },
    )
    .unwrap_or_else(|error| panic!("{error:?}, edges: {:?}", request.layout.edges))
}

#[cfg(feature = "layout-shoal-flat")]
fn shoal_layout(backend: Backend, grouped: bool, struck_title: bool) -> Layout {
    use crate::graph::{AxisRoutes, FlowchartSvgEdgeGeometry, FlowchartSvgEdges, RouteTopology};
    use merman_render_core::{
        LayoutLabel,
        graph_layout::contour::ShapePortProfile,
        route_types::{Axis, Endpoint, RoutePoint, Side},
    };

    // The facade owns the Shoal solver. Supply its projected edge arena and parent ledger here.
    let label = |x, y, width, height| LayoutLabel {
        x,
        y,
        width,
        height,
    };
    let node = |id: &str, x, y, width, height| LayoutNode {
        id: id.into(),
        x,
        y,
        width,
        height,
        is_cluster: false,
        label_width: Some(64.0),
        label_height: Some(16.0),
    };
    let last = if grouped { "collapsed" } else { "c" };
    let nodes = vec![
        node("a", 60.0, 80.0, 80.0, 44.0),
        node("b", 180.0, 80.0, 80.0, 44.0),
        node(last, 350.0, 120.0, 108.0, 80.0),
    ];
    let clusters = grouped
        .then(|| LayoutCluster {
            id: "expanded".into(),
            x: 145.0,
            y: 80.0,
            width: 270.0,
            height: 120.0,
            diff: 0.0,
            offset_y: 0.0,
            title: "Expanded".into(),
            title_label: label(145.0, 40.0, 80.0, 16.0),
            requested_dir: None,
            effective_dir: "LR".into(),
            padding: 8.0,
            title_margin_top: 0.0,
            title_margin_bottom: 0.0,
        })
        .into_iter()
        .collect::<Vec<_>>();
    let route = |start, end| {
        Some(RouteTopology {
            endpoints: (Endpoint::Node(start), Endpoint::Node(end)),
            ports: (Side::Right, Side::Left),
            knots: Vec::new(),
            corridor_clearance: 16.0,
        })
    };
    let profiles = nodes
        .iter()
        .map(|node| ShapePortProfile::rectangle(node.width, node.height))
        .collect();
    let axis = AxisRoutes {
        nodes: profiles,
        group_parents: vec![None; clusters.len()],
        struck_group_titles: struck_title
            .then(|| "expanded".into())
            .into_iter()
            .collect(),
        border_stitches: Vec::new(),
        clearance: Default::default(),
        routes: vec![route(0, 1), route(1, 2)],
        svg_edges: Some(FlowchartSvgEdges {
            arena: Box::new(vec![
                RoutePoint::new(100.0, 80.0, Axis::Horizontal),
                RoutePoint::new(140.0, 80.0, Axis::Horizontal),
                RoutePoint::new(220.0, 80.0, Axis::Horizontal),
                RoutePoint::new(255.0, 80.0, Axis::Horizontal),
                RoutePoint::new(255.0, 120.0, Axis::Vertical),
                RoutePoint::new(296.0, 120.0, Axis::Horizontal),
            ]),
            edges: vec![
                FlowchartSvgEdgeGeometry {
                    range: 0..2,
                    label: Some(label(120.0, 80.0, 34.0, 16.0)),
                },
                FlowchartSvgEdgeGeometry {
                    range: 2..6,
                    label: None,
                },
            ],
        }),
    };
    let owner = grouped.then_some(0);
    Layout {
        order: HashMap::from([(
            String::new(),
            nodes.iter().map(|node| node.id.clone()).collect(),
        )]),
        nodes,
        edges: Vec::new(),
        clusters,
        backend,
        axis: Some(axis),
        owners: FlowchartEdgeOwners::from_semantic_indices([0, 1])
            .with_solved_node_parents(vec![owner, owner, None]),
    }
}

struct Element<'a> {
    tag: BytesStart<'a>,
    body: &'a str,
    translation: Vec2,
}

fn attribute(tag: &BytesStart<'_>, name: &str) -> Option<String> {
    tag.try_get_attribute(name).unwrap().map(|attr| {
        attr.normalized_value(XmlVersion::Implicit1_0)
            .unwrap()
            .into_owned()
    })
}

#[track_caller]
fn element<'a>(svg: &'a str, name: &str, matches: impl Fn(&BytesStart<'_>) -> bool) -> Element<'a> {
    let mut reader = Reader::from_str(svg);
    let mut translations = vec![Vec2::ZERO];
    loop {
        let (tag, nested) = match reader.read_event().unwrap() {
            Event::Start(tag) => (tag, true),
            Event::Empty(tag) => (tag, false),
            Event::End(_) => {
                translations.pop();
                continue;
            }
            Event::Eof => panic!("missing SVG element {name}"),
            _ => continue,
        };
        let mut translation = *translations.last().unwrap();
        if let Some(transform) = attribute(&tag, "transform")
            && let Some(coords) = transform
                .strip_prefix("translate(")
                .and_then(|value| value.strip_suffix(')'))
        {
            let mut coords = coords.split([',', ' ']).filter(|part| !part.is_empty());
            translation += Vec2::new(
                coords.next().unwrap().parse().unwrap(),
                coords.next().unwrap_or("0").parse().unwrap(),
            );
        }
        if tag.name().as_ref() == name && matches(&tag) {
            let body = if nested {
                let range = reader.read_to_end(tag.name()).unwrap();
                &svg[range.start as usize..range.end as usize]
            } else {
                ""
            };
            return Element {
                tag,
                body,
                translation,
            };
        }
        if nested {
            translations.push(translation);
        }
    }
}

impl<'a> Element<'a> {
    fn attr(&self, name: &str) -> String {
        attribute(&self.tag, name)
            .unwrap_or_else(|| panic!("missing attribute {name} on {:?}", self.tag))
    }

    fn number(&self, name: &str) -> f64 {
        self.attr(name).trim_end_matches("px").parse().unwrap()
    }

    fn child(&self, name: &str, matches: impl Fn(&BytesStart<'_>) -> bool) -> Element<'a> {
        let mut child = element(self.body, name, matches);
        child.translation += self.translation;
        child
    }
}

fn class(name: &str) -> impl Fn(&BytesStart<'_>) -> bool + '_ {
    move |tag| {
        attribute(tag, "class")
            .is_some_and(|classes| classes.split_ascii_whitespace().any(|class| class == name))
    }
}

fn owner(id: &str, kind: &str) -> impl Fn(&BytesStart<'_>) -> bool {
    move |tag| {
        attribute(tag, "data-id").as_deref() == Some(id)
            && attribute(tag, "data-et").as_deref() == Some(kind)
    }
}

#[cfg(any(feature = "layout-dagre", feature = "layout-shoal-flat"))]
fn property<'a>(declarations: &'a str, name: &str) -> Option<&'a str> {
    declarations
        .split(';')
        .rev()
        .filter_map(|declaration| declaration.split_once(':'))
        .find_map(|(key, value)| {
            (key.trim() == name).then(|| value.trim().trim_end_matches("!important").trim())
        })
}

// Use the relevant renderer-owned rules in cascade order, then the inline declaration.
#[cfg(any(feature = "layout-dagre", feature = "layout-shoal-flat"))]
fn paint_value(
    css: &str,
    element: &Element<'_>,
    selectors: &[&str],
    property_name: &str,
) -> String {
    if let Some(value) = attribute(&element.tag, "style")
        .and_then(|style| property(&style, property_name).map(str::to_owned))
    {
        return value;
    }
    selectors
        .iter()
        .rev()
        .find_map(|selector| {
            css.split('}')
                .filter_map(|rule| rule.rsplit_once('{'))
                .filter(|(names, _)| {
                    names
                        .split(',')
                        .any(|name| name.trim() == format!("#agentflow-compact-test {selector}"))
                })
                .filter_map(|(_, declarations)| property(declarations, property_name))
                .next_back()
        })
        .map_or_else(|| element.attr(property_name), str::to_owned)
}

fn draw_items(draw: &DrawList, role: DrawRole) -> impl Iterator<Item = &DrawItem> {
    draw.groups()
        .iter()
        .filter(move |group| group.role == role)
        .flat_map(|group| &group.items)
}

fn close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() <= 1e-6, "{actual} != {expected}");
}

fn point(actual: [f64; 2], expected: [f64; 2]) {
    for (actual, expected) in actual.into_iter().zip(expected) {
        close(actual, expected);
    }
}

#[cfg(any(feature = "layout-dagre", feature = "layout-shoal-flat"))]
fn color(actual: Option<DrawColor>, css: &str, opacity: f64) {
    if css == "none" {
        assert!(actual.is_none_or(|color| color.alpha == 0.0));
        return;
    }
    let actual = actual.unwrap();
    let expected = merman_model::css_color::parse(css).unwrap().rgba;
    assert_eq!(
        [actual.red, actual.green, actual.blue],
        [expected.red, expected.green, expected.blue]
    );
    close(actual.alpha, expected.alpha * opacity);
}

#[cfg(any(feature = "layout-dagre", feature = "layout-shoal-flat"))]
fn assert_rect(item: &DrawItem, svg: &Element<'_>, css: &str, selectors: &[&str]) {
    let DrawItem::Rect {
        bounds,
        radius,
        paint,
    } = item
    else {
        panic!("expected rectangle: {item:?}")
    };
    close(bounds.x, svg.number("x") + svg.translation.x);
    close(bounds.y, svg.number("y") + svg.translation.y);
    close(bounds.width, svg.number("width"));
    close(bounds.height, svg.number("height"));
    close(
        *radius,
        attribute(&svg.tag, "rx").map_or(0.0, |radius| radius.parse().unwrap()),
    );
    color(paint.fill, &paint_value(css, svg, selectors, "fill"), 1.0);
    let stroke = paint.stroke.unwrap();
    color(
        Some(stroke.color),
        &paint_value(css, svg, selectors, "stroke"),
        1.0,
    );
    close(
        stroke.width,
        paint_value(css, svg, selectors, "stroke-width")
            .trim_end_matches("px")
            .parse()
            .unwrap(),
    );
}

#[cfg(any(feature = "layout-dagre", feature = "layout-shoal-flat"))]
fn body_selectors(owner: &Element<'_>, class: &str) -> Vec<String> {
    let mut selectors = vec![format!(".{class} rect")];
    if class == "cluster" {
        selectors.push(".flow-cluster rect".into());
    }
    if let Some(color) = attribute(&owner.tag, "data-color-id") {
        selectors.push(format!(
            r#"[data-look="classic"][data-color-id="{color}"].{class} rect"#
        ));
    }
    if let Some(border) = attribute(&owner.tag, "data-merman-agentflow-border") {
        selectors.push(format!(r#"[data-merman-agentflow-border="{border}"]>rect"#));
    }
    selectors
}

#[cfg(any(feature = "layout-dagre", feature = "layout-shoal-flat"))]
fn assert_containers(draw: &DrawList, parity: &str) {
    let stylesheet = element(parity, "style", |_| true);
    let css = quick_xml::escape::unescape(stylesheet.body).unwrap();
    // Canonical rendering can put the shell on a separate background layer.
    let expanded = element(parity, "g", class("flow-cluster"));
    let cluster = draw_items(draw, DrawRole::Cluster)
        .find(|item| matches!(item, DrawItem::Rect { .. }))
        .unwrap();
    let selectors = body_selectors(&expanded, "cluster");
    assert_rect(
        cluster,
        &expanded.child("rect", |_| true),
        &css,
        &selectors.iter().map(String::as_str).collect::<Vec<_>>(),
    );

    let collapsed = element(parity, "g", owner("collapsed", "node"));
    let rect = collapsed.child("rect", class("flow-collapsed"));
    assert_eq!(rect.number("rx"), 10.0);
    let mut items = draw_items(draw, DrawRole::Node).peekable();
    while !items
        .peek()
        .is_some_and(|item| matches!(item, DrawItem::Rect { radius: 10.0, .. }))
    {
        assert!(items.next().is_some(), "missing collapsed rectangle");
    }
    let selectors = body_selectors(&collapsed, "node");
    assert_rect(
        items.next().unwrap(),
        &rect,
        &css,
        &selectors.iter().map(String::as_str).collect::<Vec<_>>(),
    );

    let DrawItem::Text(title) = items.next().unwrap() else {
        panic!("expected collapsed title")
    };
    assert_eq!(title.text, "Collapsed");
    let text = collapsed.child("text", |_| true);
    color(
        Some(title.style.fill),
        &paint_value(&css, &text, &[".label text"], "fill"),
        1.0,
    );
    let separator = collapsed.child("line", class("collapsed-separator"));
    let DrawItem::Path(path) = items.next().unwrap() else {
        panic!("expected separator")
    };
    let [
        DrawPathCommand::MoveTo { end: start },
        DrawPathCommand::LineTo { end },
    ] = path.commands.as_slice()
    else {
        panic!("expected separator coordinates")
    };
    for (point_value, x, y) in [(*start, "x1", "y1"), (*end, "x2", "y2")] {
        point(
            point_value,
            [
                separator.number(x) + separator.translation.x,
                separator.number(y) + separator.translation.y,
            ],
        );
    }
    let stroke = path.paint.stroke.unwrap();
    assert_eq!(stroke.dash, Some([3.0, 3.0]));
    let selectors = [".node .collapsed-separator"];
    color(
        Some(stroke.color),
        &paint_value(&css, &separator, &selectors, "stroke"),
        1.0,
    );
    close(
        stroke.width,
        paint_value(&css, &separator, &selectors, "stroke-width")
            .trim_end_matches("px")
            .parse()
            .unwrap(),
    );

    let dot = collapsed.child("circle", class("collapsed-indicator"));
    let selectors = [".node .collapsed-indicator"];
    let dot_color = paint_value(&css, &dot, &selectors, "fill");
    let opacity = paint_value(&css, &dot, &selectors, "opacity")
        .parse()
        .unwrap();
    for spacing in [0.0, 10.0, 20.0] {
        let DrawItem::Circle {
            center,
            radius,
            paint,
        } = items.next().unwrap()
        else {
            panic!("expected collapsed indicator")
        };
        point(
            *center,
            [
                dot.number("cx") + dot.translation.x + spacing,
                dot.number("cy") + dot.translation.y,
            ],
        );
        close(*radius, dot.number("r"));
        color(paint.fill, &dot_color, opacity);
        assert!(paint.stroke.is_none());
    }
}

fn edge_paths(draw: &DrawList) -> impl Iterator<Item = (&DrawPath, bool)> {
    draw_items(draw, DrawRole::Edge).map(|item| match item {
        DrawItem::Path(path) => (path, false),
        DrawItem::WindowedPath { path, window } => {
            assert!(!window.cutouts.is_empty());
            (path, true)
        }
        _ => panic!("expected edge shaft: {item:?}"),
    })
}

fn assert_edges(draw: &DrawList, parity: &str, cutout: bool) {
    use kurbo::{BezPath, PathEl};

    let paths: Vec<_> = edge_paths(draw).collect();
    let [sequence, reference] = paths.as_slice() else {
        panic!("expected two edges")
    };
    assert_eq!(sequence.1, cutout);
    assert!(!reference.1);
    assert!(sequence.0.end_marker.is_some());
    assert!(reference.0.end_marker.is_none());
    assert_eq!(reference.0.paint.stroke.unwrap().dash, Some([2.0, 2.0]));
    for (index, (path, is_windowed)) in paths.into_iter().enumerate() {
        let arrow = path.end_marker.is_some();
        let shaft = element(parity, "path", owner(&format!("edge-{index}"), "edge"));
        assert_eq!(attribute(&shaft.tag, "clip-path").is_some(), is_windowed);
        let parity_path = BezPath::from_svg(&shaft.attr("d")).unwrap();
        let position = |point: kurbo::Point| {
            [
                (point.x + shaft.translation.x),
                (point.y + shaft.translation.y),
            ]
        };
        let (PathEl::MoveTo(start), Some(end)) = (
            parity_path.elements()[0],
            parity_path.elements().last().unwrap().end_point(),
        ) else {
            panic!("unexpected Parity path")
        };
        let Some(DrawPathCommand::MoveTo { end: draw_start }) = path.commands.first() else {
            panic!("unexpected DrawList path")
        };
        let draw_end = match path.commands.last().unwrap() {
            DrawPathCommand::LineTo { end }
            | DrawPathCommand::CubicTo { end, .. }
            | DrawPathCommand::ArcTo { end, .. } => *end,
            command => panic!("unexpected terminal command {command:?}"),
        };
        point(*draw_start, position(start));
        point(draw_end, position(end));
        if arrow {
            let marker = &draw.markers()[path.end_marker.unwrap()];
            let id = attribute(&shaft.tag, "marker-end").unwrap_or_else(|| {
                let edge_id = shaft.attr("id");
                element(parity, "path", |tag| {
                    attribute(tag, "data-merman-marker-for").as_deref() == Some(edge_id.as_str())
                })
                .attr("marker-end")
            });
            let id = id.strip_prefix("url(#").unwrap().strip_suffix(')').unwrap();
            let parity_marker = element(parity, "marker", |tag| {
                attribute(tag, "id").as_deref() == Some(id)
            });
            point(
                marker.reference,
                [parity_marker.number("refX"), parity_marker.number("refY")],
            );
            close(marker.width, parity_marker.number("markerWidth"));
            close(marker.height, parity_marker.number("markerHeight"));
        }
    }
    let label = draw_items(draw, DrawRole::EdgeLabel)
        .find_map(|item| match item {
            DrawItem::TextRuns(label) => Some(label),
            _ => None,
        })
        .unwrap();
    assert_eq!(label.runs[0].text, "result");
    let svg_label = element(parity, "g", class("edgeLabel"));
    let text = svg_label.child("text", |_| true);
    assert!(text.body.contains(">result<"));
}

#[cfg(any(feature = "layout-dagre", feature = "layout-shoal-flat"))]
fn native_theme() -> FamilyTheme {
    let theme = ThemeCompiler::new()
        .compile_preset(BuiltinPreset::Studio, None)
        .unwrap();
    let mut theme = theme.family("agentflow").clone();
    theme.elevation = Elevation::Flat;
    theme.form.container_radius = 13.0;
    theme.form.stroke_width = 2.25;
    theme.form.edge_label_bg = EdgeLabelBackground::Transparent;
    theme
}

#[cfg(any(feature = "layout-dagre", feature = "layout-shoal-flat"))]
fn palette_config(curve: &str) -> Value {
    let mut config = config(curve);
    config["theme"] = json!("redux-color");
    let variables = config["themeVariables"].as_object_mut().unwrap();
    variables.insert(
        "borderColorArray".into(),
        json!([
            "#194171", "#575435", "#035442", "#444444", "#555555", "#666666", "#777777", "#8293aa",
            "#984360"
        ]),
    );
    variables.insert(
        "bkgColorArray".into(),
        json!([
            "#ddeeff", "#ffeecc", "#cceedd", "#ffffff", "#ffffff", "#ffffff", "#ffffff", "#202020",
            "#353535"
        ]),
    );
    config
}

#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
fn check_metadata(draw: &DrawList, svg: &str) {
    let root = element(svg, "svg", |_| true);
    for (tag, aria, text) in [
        ("title", "aria-labelledby", draw.metadata().title.as_deref()),
        (
            "desc",
            "aria-describedby",
            draw.metadata().description.as_deref(),
        ),
    ] {
        let metadata = root.child(tag, |_| true);
        assert_eq!(metadata.attr("id"), root.attr(aria));
        let decoded = quick_xml::escape::unescape(metadata.body)
            .unwrap()
            .replace("\r\n", "\n");
        assert_eq!(text, Some(decoded.as_str()));
        assert!(
            decoded
                .chars()
                .all(merman_render_core::xml::is_xml_1_0_char)
        );
    }
}

#[cfg(feature = "layout-dagre")]
#[test]
fn dagre_agentflow_compact_projects_classic_palette_and_theme_v2_paint() {
    let theme = native_theme();
    for (config, native) in [
        (config("linear"), None),
        (palette_config("linear"), None),
        (config("linear"), Some(&theme)),
    ] {
        with_request(
            Backend::Dagre,
            agentflow(true),
            config,
            native,
            |request, services| {
                let parity = render_parity(request, services).unwrap();
                let draw = draw_list(request, services);
                assert_eq!(draw.schema_version(), DRAW_LIST_SCHEMA_VERSION);
                assert_eq!(draw.family(), "agentflow");
                assert_containers(&draw, parity.as_str());
                assert_edges(&draw, parity.as_str(), false);
                check_metadata(&draw, parity.as_str());
                assert_eq!(draw.metadata().title.as_deref(), Some("Agent & Review"));
                assert_eq!(
                    draw.metadata().description.as_deref(),
                    Some("Delegate <work>\nHere ]]> 😀 &")
                );
                let compact = render_native_compact(request, services, true, true).unwrap();
                check_metadata(&draw, &compact);
                let wire = draw.to_json_bounded(services.work_meter).unwrap();
                assert_eq!(DrawList::from_json(&wire).unwrap(), draw);
            },
        );
    }
}

#[cfg(feature = "layout-elk")]
#[test]
fn elk_agentflow_compact_admits_rounded_straight_shafts_with_line_hops_disabled() {
    with_request(
        Backend::Elk,
        agentflow(false),
        config("rounded"),
        None,
        |request, services| {
            let parity = render_parity(request, services).unwrap();
            let draw = draw_list(request, services);
            assert_edges(&draw, parity.as_str(), false);
            check_metadata(&draw, parity.as_str());
        },
    );
    let mut values = config("rounded");
    values["elk"]["lineHops"] = json!(true);
    with_request(
        Backend::Elk,
        agentflow(false),
        values,
        None,
        |request, services| {
            assert!(matches!(
                scene_error(request, services),
                Error::UnsupportedSvgOutputProfile {
                    reason: "flowchart-elk-line-hops",
                    ..
                }
            ));
        },
    );
}

#[cfg(feature = "layout-shoal-flat")]
#[test]
fn shoal_agentflow_compact_matches_canonical_routes_and_caption_policy() {
    let theme = native_theme();
    for curve in ["linear", "basis", "rounded"] {
        for native in [None, Some(&theme)] {
            with_request(
                Backend::Shoal {
                    struck_title: false,
                },
                agentflow(true),
                palette_config(curve),
                native,
                |request, services| {
                    let parity = render_parity(request, services).unwrap();
                    let draw = draw_list(request, services);
                    assert_containers(&draw, parity.as_str());
                    assert_edges(&draw, parity.as_str(), native.is_some());
                    if native.is_none() {
                        let layers = draw.edge_layers();
                        assert_eq!(layers.clips.iter().flatten().count(), 1);
                        close(layers.clips.iter().flatten().next().unwrap().radius, 10.0);
                        assert!(!layers.paths.iter().flatten().collect::<Vec<_>>().is_empty());
                    }
                },
            );
        }
    }
}

fn scene_error(
    request: FlowchartSvgModelRequest<'_>,
    services: &FlowchartSvgServices<'_>,
) -> Error {
    let bytes = services.work_meter.projected_svg_bytes();
    let result = with_native_compact_scene::<()>(
        request,
        services,
        true,
        true,
        false,
        NativeMathFallbackPolicy::Strict,
        |_, _, _| panic!("unsupported or cancelled scene was published"),
    );
    assert_eq!(services.work_meter.projected_svg_bytes(), bytes);
    result.unwrap_err()
}

#[cfg(all(not(feature = "rough-svg"), feature = "layout-shoal-flat"))]
#[test]
fn hand_drawn_requires_rough_svg() {
    for look in ["handDrawn", "sketch"] {
        let mut values = config("linear");
        values["look"] = json!(look);
        with_request(
            Backend::Shoal {
                struck_title: false,
            },
            agentflow(false),
            values,
            None,
            |request, services| {
                let missing = |error| matches!(error, Error::MissingCapability { capability: merman_render_core::RenderCapability::RoughSvg, diagram_type } if diagram_type == "agentflow");
                assert!(missing(scene_error(request, services)));
                let error = crate::svg::paint::with_flowchart_paint_context(
                    request,
                    services,
                    |_, _, _| Ok(()),
                )
                .unwrap_err();
                assert!(missing(error));
            },
        );
    }
}

#[test]
fn agentflow_compact_rejects_unsupported_input_and_emit_cancellation_before_visit() {
    #[cfg(feature = "layout-dagre")]
    let (backend, curve) = (Backend::Dagre, "linear");
    #[cfg(all(not(feature = "layout-dagre"), feature = "layout-elk"))]
    let (backend, curve) = (Backend::Elk, "rounded");
    #[cfg(not(any(feature = "layout-dagre", feature = "layout-elk")))]
    let (backend, curve) = (
        Backend::Shoal {
            struck_title: false,
        },
        "linear",
    );

    for (key, value) in [
        ("look", json!("neo")),
        #[cfg(feature = "rough-svg")]
        ("look", json!("handDrawn")),
        ("htmlLabels", json!(true)),
    ] {
        let mut values = config(curve);
        values[key] = value;
        with_request(
            backend,
            agentflow(false),
            values,
            None,
            |request, services| {
                assert!(matches!(
                    scene_error(request, services),
                    Error::UnsupportedSvgOutputProfile {
                        profile: SvgOutputProfile::NativeCompact,
                        ..
                    }
                ));
            },
        );
    }
    with_request(
        backend,
        agentflow(false),
        config(curve),
        None,
        |request, services| {
            services.work_meter.control().cancel();
            let before = services.work_meter.used();
            assert!(
                matches!(scene_error(request, services), Error::Cancelled(error) if error.phase == OperationPhase::Emit)
            );
            assert_eq!(services.work_meter.used(), before);
        },
    );
}
