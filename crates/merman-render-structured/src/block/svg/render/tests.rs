use super::*;
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::{
    families::block::BlockDiagramRenderModel,
    family::DiagramFamilyId,
    presentation::{PresentationConfig, RenderSemanticModel},
    runtime::RuntimePolicy,
};
use merman_render_core::resources::{
    RenderResourcePolicy, ResourceLimitCause, ResourceLimitId, ResourceLimitPhase,
};
use merman_render_core::text::DeterministicTextMeasurer;
use merman_render_core::{
    LayoutEdge, LayoutNode, LayoutPoint,
    svg_css::{SvgDiagramIdProjection, SvgId},
};
use merman_theme_contract::v2::{Color, FamilyTheme};
use std::cell::Cell;
use std::fmt;
use std::ops::Range;

const BOUNDED_BLOCK_SOURCE: &str = r#"block
  A["Alpha"] --> B["Beta"]
  classDef branded fill:#696,stroke:#333
  class A branded
"#;

#[cfg(feature = "rough-svg")]
#[test]
fn block_shared_rough_protocol_matches_fixed_head_and_following_prng() {
    use merman_render_core::rough_svg::{ops_to_svg_path_d, paths::fixed_head_protocol};
    for seed in [0.0, 1.0, -1.0] {
        for path in [
            "M0 0 L40 0 L40 20 L0 20 Z",
            "M0 0 C0 40 60 40 60 0 Z",
            "M0 0 C0 40 60 40 60 0 Z M80 0 C80 20 100 20 100 0 Z",
        ] {
            let randomness = || {
                roughr::core::RoughRandomness::new(
                    roughr::core::RoughJsSeed::new(seed),
                    roughr::core::RoughMathRandom::new(7),
                )
            };
            let expected_randomness = randomness();
            let actual_randomness = randomness();
            let expected =
                fixed_head_protocol::outline_first_paths(path, &expected_randomness, false);
            let meter = merman_render_core::resources::OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input(),
            );
            let actual = roughjs_paths_for_svg_path(path, 1.3, "0 0", &meter, &actual_randomness)
                .expect("Block's shared outline-first protocol must remain renderable");
            assert_eq!(
                actual,
                (
                    ops_to_svg_path_d(&expected.0),
                    ops_to_svg_path_d(&expected.1)
                ),
                "HEAD={}, seed={seed}, path={path}",
                fixed_head_protocol::SOURCE_COMMIT
            );
            let mut expected_options = roughr::core::OptionsBuilder::default()
                .randomness(expected_randomness)
                .roughness(0.0)
                .build()
                .unwrap();
            let mut actual_options = roughr::core::OptionsBuilder::default()
                .randomness(actual_randomness)
                .roughness(0.0)
                .build()
                .unwrap();
            assert!(
                roughr::renderer::line::<f64>(1.0, 2.0, 30.0, 40.0, &mut actual_options)
                    == fixed_head_protocol::zero_roughness_line(
                        [1.0, 2.0],
                        [30.0, 40.0],
                        &mut expected_options
                    ),
                "following HEAD PRNG differs for seed={seed}"
            );
        }
    }
}

#[cfg(not(feature = "rough-svg"))]
#[test]
fn block_requires_rough_svg_for_hand_drawn_and_parity_shapes() {
    for source in [
        "---\nconfig: {look: handDrawn}\n---\nblock\nA\n",
        "block\nA([\"Stadium\"])\n",
        "block\nA>\"Odd\"]\n",
    ] {
        let result = render_block_direct(
            source,
            RenderResourcePolicy::unbounded_for_trusted_input(),
            None,
            (false, None),
            |_| {},
        );
        assert!(
            matches!(result, Err(Error::MissingCapability {
            capability: merman_render_core::RenderCapability::RoughSvg,
            diagram_type,
        }) if diagram_type == "block"),
            "{source}"
        );
    }
}

fn render_block_direct_with_policy(
    policy: RenderResourcePolicy,
) -> merman_render_core::Result<root_svg::RootedSvg> {
    render_block_direct(BOUNDED_BLOCK_SOURCE, policy, None, (false, None), |_| {})
}

fn render_block_direct(
    source: &str,
    policy: RenderResourcePolicy,
    native: Option<&FamilyTheme>,
    mode: (bool, Option<Color>),
    adjust_layout: impl FnOnce(&mut BlockDiagramLayout),
) -> merman_render_core::Result<root_svg::RootedSvg> {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect("parse Block resource-bound fixture")
        .expect("detect Block resource-bound fixture")
        .into_presentation();
    let RenderSemanticModel::Block(model) = parsed.model() else {
        panic!("expected a typed Block render model");
    };
    let effective_config = &parsed.metadata().effective_config;
    // Keep this helper's resource policy targeted at emission, as before.
    let layout_meter = std::sync::Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let measurer = DeterministicTextMeasurer::default();
    let (mut layout, prepared_labels, typography_theme) = crate::block::prepare_block_layout(
        model,
        effective_config,
        native.map(|theme| (theme, None)),
        &measurer,
        &layout_meter,
    )?;
    adjust_layout(&mut layout);
    let node_bindings = BlockNodeBindings::prepare(model, &layout, &layout_meter)?;
    write_prepared_block(
        model,
        &layout,
        &node_bindings,
        &prepared_labels,
        &typography_theme,
        BlockSvgRoutes::empty(),
        &OperationWorkMeter::new(policy),
        mode,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Exercises the public writer with separately prepared inputs."
)]
fn write_prepared_block(
    model: &BlockDiagramRenderModel,
    layout: &BlockDiagramLayout,
    bindings: &BlockNodeBindings,
    labels: &BlockPreparedLabels,
    typography: &BlockTypographyThemePlan,
    routes: BlockSvgRoutes<'_>,
    work: &OperationWorkMeter,
    (shoal, canvas_background): (bool, Option<Color>),
) -> Result<root_svg::RootedSvg> {
    let projection = SvgDiagramIdProjection::new(work);
    let diagram_id = SvgId::new("merman").unwrap().with_projection(&projection);
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    let options = BlockSvgContext {
        diagram_id,
        viewport: root_svg::RootViewportContext::new(DiagramFamilyId::BLOCK, diagram_id),
        work_meter: work,
        text_measurer: &DeterministicTextMeasurer::default(),
        operation: &operation,
        canvas_background,
        shoal,
    };
    render_block_diagram_svg_model_with_route_paint(
        layout, model, bindings, routes, typography, labels, &options,
    )
}

fn typed_model(source: &str) -> BlockDiagramRenderModel {
    let parsed = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation();
    let RenderSemanticModel::Block(model) = parsed.model() else {
        panic!("expected Block source");
    };
    model.clone()
}

#[test]
fn block_polygon_vertices_are_metered_in_label_validation_and_svg() {
    use std::sync::Arc;

    let model = typed_model("block\nA{{\"Hexagon\"}}\n");
    let meter = || OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
    let work = Arc::new(meter());
    let (layout, labels, typography) = crate::block::prepare_block_layout(
        &model,
        &PresentationConfig::default(),
        None,
        &DeterministicTextMeasurer::default(),
        &work,
    )
    .unwrap();
    let bindings = BlockNodeBindings::prepare(&model, &layout, &work).unwrap();
    let mut larger = layout.clone();
    let BlockShapeBoundary::Polygon { points, .. } = &mut larger.shape_geometries[0].boundary
    else {
        panic!("expected a polygon");
    };
    let added = 256;
    points.extend(std::iter::repeat_n(points[0].clone(), added));

    let validation_work = |layout| {
        let work = meter();
        labels
            .validate(&model, layout, typography.css_binding().html_labels, &work)
            .unwrap();
        work.used()
    };
    assert_eq!(validation_work(&larger) - validation_work(&layout), added);

    let svg_work = |layout| {
        let work = meter();
        write_prepared_block(
            &model,
            layout,
            &bindings,
            &labels,
            &typography,
            BlockSvgRoutes::empty(),
            &work,
            (false, None),
        )
        .unwrap();
        work.used()
    };
    assert!(svg_work(&larger) - svg_work(&layout) >= 3 * added);
}

#[test]
fn public_writer_rejects_prepared_labels_from_another_model_or_layout() {
    let model = typed_model("block\nA[\"First\"] B[\"Second\"]\nA -- \"note\" --> B\n");
    let mut equal_length = model.clone();
    equal_length.blocks_flat[1].label = "Other".into();
    equal_length.edges[0].label = "more".into();
    let longer = typed_model("block\nA[\"First\"] B[\"Second\"] C\nA -- \"note\" --> B\n");
    let work = std::sync::Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let prepare = |model| {
        crate::block::prepare_block_layout(
            model,
            &PresentationConfig::default(),
            None,
            &DeterministicTextMeasurer::default(),
            &work,
        )
        .unwrap()
    };
    let (mut layout, labels, typography) = prepare(&model);
    let render = |model: &BlockDiagramRenderModel,
                  layout: &BlockDiagramLayout,
                  typography: &BlockTypographyThemePlan| {
        let bindings = BlockNodeBindings::prepare(model, layout, &work).unwrap();
        write_prepared_block(
            model,
            layout,
            &bindings,
            &labels,
            typography,
            BlockSvgRoutes::empty(),
            &work,
            (false, None),
        )
    };
    assert!(render(&model, &layout, &typography).is_ok());
    for different in [&equal_length, &longer] {
        let (layout, _, typography) = prepare(different);
        assert!(matches!(
            render(different, &layout, &typography),
            Err(Error::InvalidModel { .. })
        ));
    }
    layout.nodes[0].x += 1.0;
    assert!(matches!(
        render(&model, &layout, &typography),
        Err(Error::InvalidModel { .. })
    ));
}

#[test]
fn node_records_and_edge_occurrences_own_their_svg_geometry() {
    use merman_model::families::block::BlockEdge;
    use merman_render_core::route_types::Marker;

    let mut model = typed_model(concat!(
        "block\ncolumns 3\nA[\"First\"] B((\"Second\")) C\n",
        "A -- \"forward\" --> C\nC -- \"back\" --> B\n",
    ));
    model.blocks_flat[2].id = "A".into();
    model.edges[1].end = "A".into();
    model.edges[1].id = model.edges[0].id.clone();
    model.edges.insert(
        1,
        BlockEdge {
            start: "missing".into(),
            end: "C".into(),
            ..Default::default()
        },
    );
    let work = std::sync::Arc::new(OperationWorkMeter::new(
        RenderResourcePolicy::unbounded_for_trusted_input(),
    ));
    let (layout, labels, typography) = crate::block::prepare_block_layout(
        &model,
        &PresentationConfig::default(),
        None,
        &DeterministicTextMeasurer::default(),
        &work,
    )
    .unwrap();
    assert_eq!(layout.node_records, [1, 2, 3]);
    assert_eq!(layout.edge_occurrences, [0, 2]);
    assert_ne!(layout.nodes[0].x, layout.nodes[1].x);
    assert_eq!(layout.edges[0].points[0].x, layout.nodes[1].x);
    assert_eq!(layout.edges[1].points.last().unwrap().x, layout.nodes[1].x);
    let projection = serde_json::to_value(&layout).unwrap();
    assert!(projection.get("nodeRecords").is_none());
    assert!(projection.get("edgeOccurrences").is_none());
    let route = |y| {
        Some(BlockOrthogonalRoute {
            path: format!("M0,{y}L20,{y}"),
            bounds: Bounds {
                min_x: 0.0,
                min_y: y,
                max_x: 20.0,
                max_y: y,
            },
            marker_refs: [0.0, 20.0].map(|x| LayoutPoint { x, y }),
            markers: (Marker::default(), Marker::default()),
        })
    };
    let routes = [route(11.0), None, route(22.0)];
    let bindings = BlockNodeBindings::prepare(&model, &layout, &work).unwrap();
    let svg = write_prepared_block(
        &model,
        &layout,
        &bindings,
        &labels,
        &typography,
        BlockSvgRoutes::new(&routes),
        &work,
        (false, None),
    )
    .unwrap();
    let doc = roxmltree::Document::parse(svg.as_str()).unwrap();
    let nodes: Vec<_> = doc
        .descendants()
        .filter(|node| {
            node.attribute("class")
                .is_some_and(|class| class.starts_with("node "))
        })
        .collect();
    assert!(nodes[0].children().any(|shape| shape.has_tag_name("rect")));
    assert!(
        nodes[0]
            .descendants()
            .any(|node| node.is_text() && node.text() == Some("First"))
    );
    assert!(
        nodes[1]
            .children()
            .any(|shape| shape.has_tag_name("circle"))
    );
    assert!(
        nodes[1]
            .descendants()
            .any(|node| node.is_text() && node.text() == Some("Second"))
    );
    assert_ne!(nodes[0].attribute("id"), nodes[1].attribute("id"));
    let shafts: Vec<_> = doc
        .descendants()
        .filter(|node| node.attribute("data-edge") == Some("true"))
        .collect();
    assert_eq!(shafts.len(), 2);
    assert_eq!(shafts[0].attribute("d"), Some("M0,11L20,11"));
    assert_eq!(shafts[1].attribute("d"), Some("M0,22L20,22"));
    assert_ne!(shafts[0].attribute("id"), shafts[1].attribute("id"));
}

#[test]
fn classic_box_inline_style_overrides_prepared_class_css() {
    let mut model = typed_model("block\nA\n");
    let mut class = merman_model::families::block::BlockClassDef::new("paint");
    class.styles = vec!["fill:#222 !important".into(), "Stroke-Width:6px".into()];
    model.class_defs.insert("paint".into(), class);
    let node = &mut model.blocks_flat[1];
    node.classes.push("paint".into());
    node.styles = vec![
        "FiLL:#06c".into(),
        "STROKE-WIDTH:12px !IMPORTANT".into(),
        "stroke-width:2px".into(),
    ];
    let work = std::sync::Arc::new(OperationWorkMeter::new(RenderResourcePolicy::default()));
    let (layout, labels, typography) = crate::block::prepare_block_layout(
        &model,
        &PresentationConfig::default(),
        None,
        &DeterministicTextMeasurer::default(),
        &work,
    )
    .unwrap();
    assert_eq!(
        typography.authored_node_stroke_width(&model.blocks_flat[1]),
        Some(12.0)
    );
    let bindings = BlockNodeBindings::prepare(&model, &layout, &work).unwrap();
    let svg = write_prepared_block(
        &model,
        &layout,
        &bindings,
        &labels,
        &typography,
        BlockSvgRoutes::empty(),
        &work,
        (false, None),
    )
    .unwrap();
    let doc = roxmltree::Document::parse(svg.as_str()).unwrap();
    let css = doc
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    assert!(css.contains(".paint>*{fill:#222!important;Stroke-Width:6px!important;}"));
    let rect = doc
        .descendants()
        .find(|node| node.attribute("class") == Some("basic label-container"))
        .unwrap();
    assert_eq!(
        rect.attribute("style"),
        Some("FiLL:#06c !important;STROKE-WIDTH:12px !IMPORTANT;")
    );
}

#[cfg(all(feature = "layout-shoal", feature = "rough-svg"))]
#[test]
fn classic_hand_drawn_composites_use_redux_paint_and_layered_caption_ink() {
    let source = r##"---
config:
  theme: redux-color
  look: handDrawn
  htmlLabels: false
  themeVariables:
    edgeLabelBackground: transparent
    nodeTextColor: "#333333"
    borderColorArray: ["#445566"]
    bkgColorArray: ["#aabbcc"]
---
block
  block:outer
    block:inner
      columns 2
      A B
    end
  end
  C D
  A -- "inside" --> B
  C -- "outside" --> D
  style outer fill:#000
  style inner fill:#fff,fill-opacity:0.25
"##;
    let rendered = render_block_direct(
        source,
        RenderResourcePolicy::unbounded_for_trusted_input(),
        None,
        (true, Some(Color::rgb(255, 255, 255))),
        |layout| {
            let inner = layout.nodes.iter().find(|node| node.id == "inner").unwrap();
            let outside = layout.nodes.iter().find(|node| node.id == "D").unwrap();
            for (edge, center) in layout.edges.iter_mut().zip([inner, outside]) {
                let label = edge.label.as_mut().unwrap();
                (label.x, label.y) = (center.x, center.y);
            }
        },
    )
    .unwrap();
    let document = roxmltree::Document::parse(rendered.as_str()).unwrap();
    let css = document
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .unwrap()
        .text()
        .unwrap();
    assert!(
        css.contains(r#" [data-look="handDrawn"][data-color-id="color-0"].node path.composite{stroke:#445566;fill:#aabbcc;}"#),
        "{css}"
    );
    let shells = document.descendants().filter(|node| {
        node.has_tag_name("path")
            && node
                .attribute("class")
                .is_some_and(|class| class.split_whitespace().any(|token| token == "composite"))
    });
    assert_eq!(shells.count(), 2);
    let mut captions = document
        .descendants()
        .filter(|node| node.has_tag_name("g") && node.attribute("class") == Some("edgeLabel"))
        .map(|group| {
            group
                .descendants()
                .find(|node| node.has_tag_name("text"))
                .unwrap()
        });
    assert_eq!(
        captions.next().unwrap().attribute("style"),
        Some("fill:#FFFFFF !important")
    );
    assert_eq!(captions.next().unwrap().attribute("style"), Some(""));
}

#[test]
fn open_point_fallback_can_use_the_whole_collinear_run() {
    use crate::block::BlockEdgeMarkerTheme;
    use merman_model::families::block::BlockEdge;
    use merman_theme_contract::v2::{Form, MarkerStyle};

    let mut form = Form::default();
    form.marker_style = MarkerStyle::Open;
    form.connector_width = 3.0;
    let marker_theme = BlockEdgeMarkerTheme::native(form);
    let layout = LayoutEdge {
        id: "tight".into(),
        from: "from".into(),
        to: "to".into(),
        from_cluster: None,
        to_cluster: None,
        points: [0.0, 2.5, 5.0].map(|x| LayoutPoint { x, y: 1.0 }).to_vec(),
        label: None,
        start_label_left: None,
        start_label_right: None,
        end_label_left: None,
        end_label_right: None,
        start_marker: None,
        end_marker: None,
        stroke_dasharray: None,
    };
    let mut edge = BlockEdge {
        thickness: BlockEdgeThickness::Thick,
        arrow_type_end: Some("arrow_point".into()),
        ..Default::default()
    };
    let plan = |edge: &BlockEdge| {
        block_render_marked_edge_points(
            edge,
            &layout,
            &Default::default(),
            Some(EdgeStyle::Straight),
            marker_theme,
        )
    };
    let single = plan(&edge);
    assert_eq!(single.suppressed_markers, [false; 2]);
    assert_eq!(single.rendered_points.len(), 2);
    assert_eq!(single.rendered_points[1].x, 2.0);

    edge.arrow_type_start = edge.arrow_type_end.clone();
    let collapsed = plan(&edge);
    assert_eq!(collapsed.suppressed_markers, [true; 2]);
    assert_eq!(collapsed.rendered_points[0].x, 0.0);
    assert_eq!(collapsed.rendered_points[1].x, 5.0);
}

#[cfg(feature = "layout-shoal")]
#[test]
fn a_block_caption_cutout_keeps_the_thick_marker_on_its_carrier() {
    use merman_theme_contract::v2::ThemeCompiler;

    let theme = ThemeCompiler::new()
        .compile_json(
            br#"{"schema_version":2,"extends":"paper","form":{"edge_style":"straight","marker_style":"open","connector_width":3,"edge_label_bg":"transparent"}}"#,
            None,
        )
        .unwrap();
    let rendered = render_block_direct(
        "block\ncolumns 3\nA space B\nA -- \"caption\" <==> B\n",
        RenderResourcePolicy::unbounded_for_trusted_input(),
        Some(theme.family("block")),
        (true, None),
        |layout| {
            let edge = &mut layout.edges[0];
            let target = layout
                .shape_geometries
                .iter()
                .find(|shape| shape.id == edge.to)
                .unwrap();
            let contact = target.intersect_native(&edge.points[1]);
            let label = edge.label.as_mut().unwrap();
            label.x = contact.x - 5.0;
            label.y = contact.y;
            label.width = 2.0;
            label.height = 4.0;
        },
    )
    .unwrap();
    let svg = roxmltree::Document::parse(rendered.as_str()).unwrap();
    let shaft = svg
        .descendants()
        .find(|node| node.attribute("data-edge") == Some("true"))
        .unwrap();
    assert!(
        shaft.attribute("clip-path").is_some(),
        "{}",
        rendered.as_str()
    );
    assert_eq!(
        shaft.attribute("marker-start"),
        Some("url(#merman_block-pointStart-thick)")
    );
    assert!(shaft.attribute("marker-end").is_none());
    let carrier = shaft.next_sibling_element().unwrap();
    assert_eq!(carrier.attribute("aria-hidden"), Some("true"));
    assert_eq!(carrier.attribute("d"), shaft.attribute("d"));
    assert_eq!(
        carrier.attribute("marker-end"),
        Some("url(#merman_block-pointEnd-thick)")
    );
    let defs = svg
        .descendants()
        .filter(|node| node.has_tag_name("marker"))
        .collect::<Vec<_>>();
    assert_eq!(defs.len(), 2);
    let end = defs
        .iter()
        .find(|node| node.attribute("id") == Some("merman_block-pointEnd-thick"))
        .unwrap();
    let size: f64 = end.attribute("markerWidth").unwrap().parse().unwrap();
    let width: f64 = end
        .first_element_child()
        .unwrap()
        .attribute("stroke-width")
        .unwrap()
        .parse()
        .unwrap();
    assert!((width * size / 10.0 - 6.0).abs() < 1e-8);
}

#[test]
fn block_prepared_class_css_keeps_shape_and_span_declaration_order() {
    let rendered =
        render_block_direct_with_policy(RenderResourcePolicy::unbounded_for_trusted_input())
            .expect("render prepared Block class CSS");
    let svg = rendered.as_str();
    let document = roxmltree::Document::parse(svg).expect("Block class stylesheet XML");
    let css = document
        .descendants()
        .find(|node| node.has_tag_name("style"))
        .and_then(|node| node.text())
        .expect("Block logical class stylesheet");
    assert!(css.contains(" .branded>*{fill:#696!important;stroke:#333!important;}"));
    assert!(css.contains(" .branded span{fill:#696!important;stroke:#333!important;}"));
}

#[derive(Default)]
struct RejectEscapedAmpersand {
    rejected: bool,
    writes_after_rejection: usize,
    retained: String,
}

impl RejectEscapedAmpersand {
    fn record_write(&mut self, value: &str) -> fmt::Result {
        if self.rejected {
            self.writes_after_rejection += 1;
            return Err(fmt::Error);
        }
        if value == "&amp;" {
            self.rejected = true;
            return Err(fmt::Error);
        }
        self.retained.push_str(value);
        Ok(())
    }
}

impl fmt::Write for RejectEscapedAmpersand {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        self.record_write(value)
    }
}

impl SvgOutput for RejectEscapedAmpersand {
    fn push_str(&mut self, value: &str) {
        let _ = self.record_write(value);
    }

    fn push(&mut self, value: char) {
        let mut encoded = [0u8; 4];
        let _ = self.record_write(value.encode_utf8(&mut encoded));
    }

    fn len(&self) -> usize {
        self.retained.len()
    }

    fn as_str(&self) -> &str {
        self.retained.as_str()
    }

    fn replace_range(
        &mut self,
        range: Range<usize>,
        replacement: &str,
    ) -> merman_render_core::Result<()> {
        self.retained.replace_range(range, replacement);
        Ok(())
    }

    fn checkpoint(&mut self) -> merman_render_core::Result<()> {
        if self.rejected {
            Err(merman_render_core::Error::InvalidModel {
                message: "test SVG sink rejected the escaped ampersand".to_string(),
            })
        } else {
            Ok(())
        }
    }
}

#[test]
fn block_important_declarations_stop_at_first_svg_sink_failure() {
    let polls = Cell::new(0);
    let mut out = RejectEscapedAmpersand::default();
    let declarations = [("fill", "alpha&beta<gamma"), ("stroke", "red")]
        .into_iter()
        .inspect(|_| polls.set(polls.get() + 1));

    let error = write_important_declarations(&mut XmlTextOutput::new(&mut out), declarations)
        .expect_err("the rejecting sink must stop Block class declaration emission");

    assert!(matches!(
        error,
        merman_render_core::Error::InvalidModel { .. }
    ));
    assert_eq!(polls.get(), 1, "remaining declarations must not be parsed");
    assert_eq!(
        out.writes_after_rejection, 0,
        "escaped output must stop at the first failed sink write"
    );
}

#[test]
fn block_svg_sink_accepts_exact_max_svg_bytes_and_rejects_one_byte_less() {
    let baseline =
        render_block_direct_with_policy(RenderResourcePolicy::unbounded_for_trusted_input())
            .expect("render unbounded Block SVG directly");
    let exact_bytes = baseline.len();
    assert!(exact_bytes > 1);

    let exact = render_block_direct_with_policy(
        RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, exact_bytes)
            .expect("valid exact Block SVG ceiling"),
    )
    .expect("exact Block SVG sink ceiling must succeed");
    assert_eq!(exact.as_bytes(), baseline.as_bytes());

    let below_exact = exact_bytes - 1;
    let error = render_block_direct_with_policy(
        RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, below_exact)
            .expect("valid below-exact Block SVG ceiling"),
    )
    .expect_err("one byte below the direct Block SVG size must fail inside the renderer");
    let merman_render_core::Error::ResourceLimitExceeded(limit) = error else {
        panic!("expected Block MaxSvgBytes rejection, got {error}");
    };
    assert_eq!(limit.cause, ResourceLimitCause::Ceiling);
    assert_eq!(limit.phase, ResourceLimitPhase::SvgOutput);
    assert_eq!(limit.limit, ResourceLimitId::MaxSvgBytes.as_str());
    assert_eq!(limit.max, below_exact);
    assert!(limit.actual > limit.max);
    assert!(limit.explicit_overrides.iter().any(|resource_override| {
        resource_override.id == ResourceLimitId::MaxSvgBytes
            && resource_override.value == below_exact
    }));
}

#[test]
fn block_base_marker_definitions_preserve_historical_bytes() {
    use sha2::{Digest, Sha256};
    let rendered =
        render_block_direct_with_policy(RenderResourcePolicy::unbounded_for_trusted_input())
            .unwrap();
    let svg: &str = &rendered;
    let document = roxmltree::Document::parse(svg).unwrap();
    let markers = document
        .descendants()
        .filter(|node| node.has_tag_name("marker"))
        .collect::<Vec<_>>();
    assert_eq!(markers.len(), 12);
    let range = markers.first().unwrap().range().start..markers.last().unwrap().range().end;
    assert_eq!(
        merman_model::hex_lower(&Sha256::digest(svg[range].as_bytes())),
        "f1a0eb49e563cc64e92401557a6fe52b4a9ba12b56b2a3ca2089a2f5f63dfa62",
        "the original twelve definitions retain their exact bytes and order"
    );
}

#[test]
fn diagram_id_terminal_precedes_later_block_model_validation() {
    let policy = RenderResourcePolicy::unbounded_for_trusted_input()
        .with_limit(ResourceLimitId::MaxSvgBytes, 1)
        .expect("valid SVG byte limit");
    let work_meter = OperationWorkMeter::new(policy);
    let projection = SvgDiagramIdProjection::new(&work_meter);
    let diagram_id = SvgId::new("terminal").unwrap().with_projection(&projection);
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    let measurer = DeterministicTextMeasurer::default();
    let options = BlockSvgContext {
        diagram_id,
        viewport: root_svg::RootViewportContext::new(DiagramFamilyId::BLOCK, diagram_id),
        work_meter: &work_meter,
        text_measurer: &measurer,
        operation: &operation,
        canvas_background: None,
        shoal: false,
    };
    let layout = BlockDiagramLayout {
        nodes: vec![LayoutNode {
            id: "node".to_string(),
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            is_cluster: false,
            label_width: None,
            label_height: None,
        }],
        edges: Vec::new(),
        node_records: vec![1],
        edge_occurrences: Vec::new(),
        shape_geometries: Vec::new(),
        bounds: None,
    };
    let parsed = merman_core::MermaidEngine::new()
        .parse_diagram_for_render_model_sync("block\nnode\n", merman_core::ParseOptions::strict())
        .expect("parse Block render model")
        .expect("Block input is detected")
        .into_presentation();
    let merman_model::presentation::RenderSemanticModel::Block(model) = parsed.model() else {
        panic!("expected Block render model");
    };

    let config = &parsed.metadata().effective_config;
    let typography = BlockTypographyThemePlan::resolve(config).unwrap();
    let error = render_block_diagram_svg_model_with_theme(
        &layout,
        model,
        &BlockNodeBindings::default(),
        &[],
        &typography,
        &crate::block::BlockPreparedLabels::default(),
        &options,
    )
    .expect_err("diagram-id projection must stop before missing geometry validation");
    let Error::ResourceLimitExceeded(details) = error else {
        panic!("expected SVG byte resource rejection");
    };
    assert_eq!(details.limit, ResourceLimitId::MaxSvgBytes.as_str());
}
