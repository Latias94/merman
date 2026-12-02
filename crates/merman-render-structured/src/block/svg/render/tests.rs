use super::*;
use merman_core::{MermaidEngine, ParseOptions};
use merman_model::{
    family::DiagramFamilyId, presentation::RenderSemanticModel, runtime::RuntimePolicy,
};
use merman_render_core::resources::{
    RenderResourcePolicy, ResourceLimitCause, ResourceLimitId, ResourceLimitPhase,
};
use merman_render_core::text::DeterministicTextMeasurer;
use merman_render_core::{
    LayoutNode,
    svg_css::{SvgDiagramIdProjection, SvgId},
};
use merman_theme_contract::v2::FamilyTheme;
use std::cell::Cell;
use std::fmt;
use std::ops::Range;

const BOUNDED_BLOCK_SOURCE: &str = r#"block
  A["Alpha"] --> B["Beta"]
  classDef branded fill:#696,stroke:#333
  class A branded
"#;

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

fn layout_edge(id: &str) -> LayoutEdge {
    LayoutEdge {
        id: id.to_string(),
        from: "from".to_string(),
        to: "to".to_string(),
        from_cluster: None,
        to_cluster: None,
        points: Vec::new(),
        label: None,
        start_label_left: None,
        start_label_right: None,
        end_label_left: None,
        end_label_right: None,
        start_marker: None,
        end_marker: None,
        stroke_dasharray: None,
    }
}

#[test]
fn block_layout_edge_index_preserves_first_match_and_missing_behavior() {
    let edges = [
        layout_edge("duplicate"),
        layout_edge("other"),
        layout_edge("duplicate"),
    ];
    let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
    let index = BlockLayoutEdgeIndex::new(&edges, &work).unwrap();

    assert!(std::ptr::eq(
        index.get("duplicate").expect("duplicate edge lookup"),
        &edges[0],
    ));
    assert!(std::ptr::eq(
        index.get("other").expect("unique edge lookup"),
        &edges[1],
    ));
    assert!(index.get("missing").is_none());
}

fn render_block_direct_with_policy(
    policy: RenderResourcePolicy,
) -> merman_render_core::Result<root_svg::RootedSvg> {
    render_block_direct(BOUNDED_BLOCK_SOURCE, policy, None, false, |_| {})
}

fn render_block_direct(
    source: &str,
    policy: RenderResourcePolicy,
    native: Option<&FamilyTheme>,
    shoal: bool,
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
    let work_meter = OperationWorkMeter::new(policy);
    let projection = SvgDiagramIdProjection::new(&work_meter);
    let diagram_id = SvgId::new("merman").unwrap().with_projection(&projection);
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    let options = BlockSvgContext {
        diagram_id,
        viewport: root_svg::RootViewportContext::new(DiagramFamilyId::BLOCK, diagram_id),
        work_meter: &work_meter,
        text_measurer: &measurer,
        operation: &operation,
        canvas_background: None,
        shoal,
    };
    let node_bindings = BlockNodeBindings::prepare(model, &layout, &layout_meter)?;
    render_block_diagram_svg_model_with_theme(
        &layout,
        model,
        &node_bindings,
        &[],
        &typography_theme,
        &prepared_labels,
        &options,
    )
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
    let mut layout = layout_edge("tight");
    layout.points = [0.0, 2.5, 5.0].map(|x| LayoutPoint { x, y: 1.0 }).to_vec();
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
        true,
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
