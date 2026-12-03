#![cfg(feature = "diagram-state")]

use merman_core::{MermaidEngine, ParseOptions};
use merman_model::presentation::{PresentationDiagram, RenderSemanticModel};

fn parse(source: &str) -> PresentationDiagram {
    MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .unwrap()
        .unwrap()
        .into_presentation()
}

#[test]
fn state_generated_note_rejects_later_nested_authored_identity() {
    let source = "stateDiagram-v2\nnote right of A : Generated note\nstate Panel {\n  state \"Authored\" as A----note-0\n}\n";
    let error = MermaidEngine::new()
        .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
        .expect_err("the note id belongs to an authored State inside Panel");
    assert!(
        error
            .to_string()
            .contains("Authored state id `A----note-0` conflicts with generated note id"),
        "{error}"
    );
}

#[test]
fn state_shallow_redeclarations_count_effective_parent_depth() {
    use merman_model::resources::{InputResourceLimitId, InputResourcePolicy};
    use std::fmt::Write as _;

    const DEPTH: usize = 32;
    let mut source = String::from("stateDiagram-v2\n");
    for parent in 0..DEPTH {
        writeln!(&mut source, "state S{parent} {{\n  S{}\n}}", parent + 1).unwrap();
    }
    let parsed = parse(&source);
    let RenderSemanticModel::State(state) = parsed.model() else {
        panic!("expected State");
    };
    let complexity = state.model_complexity();
    assert_eq!(complexity.nesting_depth, DEPTH);
    let error = InputResourcePolicy::default()
        .with_limit(InputResourceLimitId::MaxModelNestingDepth, DEPTH - 1)
        .unwrap()
        .check_model_complexity(complexity)
        .unwrap_err();
    assert_eq!(error.limit, "max_model_nesting_depth");
    assert_eq!(error.actual, DEPTH);
}

#[cfg(feature = "layout-dagre")]
#[test]
fn state_svg_charges_ancestors_skipped_through_note_groups() {
    use merman_model::families::state::{StateDiagramRenderEdge, StateDiagramRenderModel};
    use merman_model::family::DiagramFamilyId;
    use merman_model::runtime::RuntimePolicy;
    use merman_model::{OperationLedgerError, OperationPhase};
    use merman_render::{Error, RenderResourcePolicy, ResourceLimitId};
    use merman_render_core::resources::OperationWorkMeter;
    use merman_render_core::root_svg::RootViewportContext;
    use merman_render_core::svg_css::SvgId;
    use merman_render_core::svg_output::timing::RenderTiming;
    use merman_render_core::text::DeterministicTextMeasurer;
    use merman_render_graph::state::{
        StateRoutePlan, StateStylePlan, StateSvgContext, StateSvgRoute,
        render_state_diagram_svg_model,
    };
    use serde_json::json;

    const DEPTH: usize = 64;
    let config = json!({"look":"classic"});
    let layout = serde_json::from_value(json!({"nodes":[], "edges":[], "clusters":[]})).unwrap();
    let operation = RuntimePolicy::deterministic().begin_operation().unwrap();
    let diagram_id = SvgId::new("state-note-work").unwrap();
    let policy = RenderResourcePolicy::interactive()
        .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 12_000)
        .unwrap();
    for nested in [false, true] {
        let mut state = StateDiagramRenderModel::default();
        for slot in 0..DEPTH {
            let parent = slot
                .checked_sub(1)
                .filter(|_| nested)
                .map(|index| format!("G{index}"));
            state.nodes.push(
                serde_json::from_value(json!({
                    "id":format!("G{slot}"), "shape":"noteGroup", "isGroup":true, "parentId":parent
                }))
                .unwrap(),
            );
        }
        for id in ["A", "B"] {
            state.nodes.push(
                serde_json::from_value(json!({
                    "id":id, "shape":"rect", "parentId":nested.then(|| format!("G{}", DEPTH - 1))
                }))
                .unwrap(),
            );
        }
        for ordinal in 0..128 {
            state.edges.push(StateDiagramRenderEdge {
                id: format!("E{ordinal}"),
                start: "A".to_owned(),
                end: "B".to_owned(),
                ..Default::default()
            });
        }
        let work = OperationWorkMeter::new(policy);
        let result = render_state_diagram_svg_model(
            &layout,
            &state,
            &Default::default(),
            &StateStylePlan::resolve_classic(&state, &config, true),
            &config,
            None,
            &DeterministicTextMeasurer::default(),
            &StateSvgContext {
                diagram_id,
                viewport: RootViewportContext::new(DiagramFamilyId::STATE, diagram_id),
                route: StateSvgRoute::Prepared(&StateRoutePlan::Dagre),
                work_meter: &work,
                operation: &operation,
                render_seed: 1,
                timing: RenderTiming::disabled(),
                include_edges: false,
                include_nodes: false,
                native_theme: None,
            },
        );
        if nested {
            assert!(matches!(
                result,
                Err(Error::ResourceLimitExceeded(limit)) if limit.limit == "max_layout_work_units"
            ));
            assert!(matches!(
                work.control().terminal_checkpoint_at(OperationPhase::Emit),
                Err(OperationLedgerError::ResourceLimitExceeded(limit))
                    if limit.phase == OperationPhase::Emit
            ));
        } else {
            assert!(result.is_ok());
        }
    }
}

#[cfg(feature = "layout-shoal")]
mod shoal {
    use super::*;
    use merman_core::SemanticParser;
    use merman_model::families::state::{
        StateDiagramRenderModel, StateStyleClass, StateTerminalView,
    };
    use merman_model::presentation::PresentationDataError;
    use merman_model::resources::{
        InputResourceLimitId, InputResourcePolicy, model_complexity_from_semantic_model,
    };
    use merman_model::{OperationControl, SemanticDiagramModel};
    use merman_render::environment::RenderEnvironment;
    use merman_render::family::{self, FamilyRenderArtifact};
    use merman_render::model::StateDiagramLayout;
    use merman_render::theme::NativeTheme;
    use merman_render::{
        Error, LayoutAdaptation, LayoutOptions, RenderResourcePolicy, ResourceLimitId,
    };
    use merman_theme_contract::v2::ThemeCompiler;
    use roxmltree::Document;
    use serde_json::json;

    fn shoal_source(config: &str, body: &str) -> String {
        format!(
            "---\nconfig:\n  layout: shoal\n  look: classic\n{config}---\nstateDiagram-v2\n{body}"
        )
    }

    fn parse_shoal(config: &str, body: &str) -> PresentationDiagram {
        parse(&shoal_source(config, body))
    }

    fn edit_state(
        parsed: PresentationDiagram,
        edit: impl FnOnce(&mut StateDiagramRenderModel),
    ) -> PresentationDiagram {
        let (metadata, mut model, context) = parsed.into_parts();
        let RenderSemanticModel::State(state) = &mut model else {
            panic!("expected State");
        };
        edit(state);
        PresentationDiagram::try_from_frozen(
            metadata,
            model,
            context,
            &InputResourcePolicy::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap()
    }

    fn compact_theme() -> NativeTheme {
        NativeTheme::new(
            ThemeCompiler::new()
                .compile_json(
                    br#"{"schema_version":2,"extends":"studio","form":{"density":"compact"}}"#,
                    None,
                )
                .unwrap(),
        )
    }

    fn geometry(artifact: &FamilyRenderArtifact<'_>) -> StateDiagramLayout {
        serde_json::from_value(
            artifact.layout_geometry_json().unwrap()["layout"]["StateDiagramV2"].clone(),
        )
        .unwrap()
    }

    #[test]
    fn state_shoal_rejects_final_note_cycle_with_explicit_directions() {
        let parsed = edit_state(parse_shoal("", "Seed\n"), |state| {
            state.nodes = serde_json::from_value(json!([
                {"id":"A", "shape":"roundedWithTitle", "isGroup":true, "dir":"TB", "parentId":"Other"},
                {"id":"Other", "shape":"roundedWithTitle", "isGroup":true, "dir":"TB", "parentId":"A----parent"},
                {"id":"A----parent", "shape":"noteGroup", "isGroup":true, "dir":"LR"}
            ]))
            .unwrap();
        });
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let error = family::prepare(&parsed, &LayoutOptions::default(), session)
            .err()
            .expect("moving A's note wrapper under Other creates a final cycle");
        let Error::InvalidModel { message } = error else {
            panic!("expected final State containment error, got {error}");
        };
        assert!(message.contains("state parent cycle"), "{message}");
    }

    fn assert_source_depth_admission(source: &str, depth: usize) {
        let semantic = SemanticParser::new().parse_diagram_sync(source).unwrap();
        let complexity = model_complexity_from_semantic_model(&semantic.model);
        let SemanticDiagramModel::State(model) = &semantic.model else {
            panic!("expected semantic State");
        };
        assert_eq!(complexity.nesting_depth, depth);
        assert_eq!(
            StateTerminalView::from_semantic(model).complexity(),
            complexity
        );
        let parsed = parse(source);
        let RenderSemanticModel::State(state) = parsed.model() else {
            panic!("expected presentation State");
        };
        assert_eq!(
            StateTerminalView::from_render(state)
                .complexity()
                .nesting_depth,
            depth
        );
        assert_eq!(state.model_complexity().nesting_depth, depth);

        for maximum in [depth, depth - 1] {
            let input_policy = InputResourcePolicy::default()
                .with_limit(InputResourceLimitId::MaxModelNestingDepth, maximum)
                .unwrap();
            let semantic_admission = input_policy.check_model_complexity(complexity);
            let (metadata, model, context) = parsed.clone().into_parts();
            let frozen_admission = PresentationDiagram::try_from_frozen(
                metadata,
                model,
                context,
                &input_policy,
                &OperationControl::new(),
            )
            .unwrap();
            let render_policy = RenderResourcePolicy::interactive()
                .with_limit(ResourceLimitId::MaxModelNestingDepth, maximum)
                .unwrap();
            let session = RenderEnvironment::deterministic()
                .with_resource_policy(render_policy)
                .begin_session()
                .unwrap();
            let layout_admission = family::prepare(&parsed, &LayoutOptions::default(), session);
            if maximum == depth {
                semantic_admission.unwrap();
                frozen_admission.unwrap();
                layout_admission.unwrap();
            } else {
                let semantic_limit = semantic_admission.unwrap_err();
                let PresentationDataError::ResourceLimit(frozen_limit) =
                    frozen_admission.unwrap_err()
                else {
                    panic!("expected frozen State depth rejection");
                };
                let Some(Error::ResourceLimitExceeded(layout_limit)) = layout_admission.err()
                else {
                    panic!("expected State layout depth rejection");
                };
                assert_eq!(semantic_limit.limit, "max_model_nesting_depth");
                assert_eq!(semantic_limit.actual, depth);
                assert_eq!(semantic_limit.max, maximum);
                assert_eq!(frozen_limit, semantic_limit);
                assert_eq!(layout_limit.limit, semantic_limit.limit);
                assert_eq!(layout_limit.actual, semantic_limit.actual);
                assert_eq!(layout_limit.max, semantic_limit.max);
            }
        }
    }

    #[test]
    fn state_shoal_source_note_wrappers_share_parse_and_layout_depth() {
        use std::fmt::Write as _;

        const GROUPS: usize = 8;
        let mut body = String::new();
        for slot in 0..GROUPS {
            writeln!(
                body,
                "state S{slot} {{\n  S{}\n}}\nnote right of S{slot} : Bound",
                slot + 1
            )
            .unwrap();
        }
        assert_source_depth_admission(&shoal_source("", &body), 2 * GROUPS);
    }

    #[test]
    fn state_shoal_source_structure_shares_parse_and_layout_depth() {
        use std::fmt::Write as _;

        assert_source_depth_admission(&shoal_source("", "A --> B\n"), 6);

        const DEPTH: usize = 10;
        let mut body = String::new();
        for slot in 0..DEPTH {
            writeln!(body, "state S{slot} {{").unwrap();
        }
        body.push_str("Leaf\n");
        body.push_str(&"}\n".repeat(DEPTH));
        assert_source_depth_admission(&shoal_source("", &body), DEPTH);
    }

    #[test]
    fn state_hidden_note_prefixes_do_not_inflate_frozen_or_layout_depth() {
        use merman_model::families::state::{StateNote, StateRecord};
        use merman_render_core::resources::OperationWorkMeter;
        use merman_render_core::text::DeterministicTextMeasurer;
        use merman_render_graph::state::StatePreparation;
        use std::sync::Arc;

        const HIDDEN_STATES: usize = 32;
        const ALLOWED_DEPTH: usize = 8;
        let (metadata, mut model, context) = parse_shoal("", "Seed\n").into_parts();
        let RenderSemanticModel::State(state) = &mut model else {
            panic!("expected State");
        };
        state.states.insert(
            "Hidden".to_owned(),
            StateRecord {
                note: Some(StateNote {
                    text: "Floating".to_owned(),
                    position: None,
                }),
                ..Default::default()
            },
        );
        for slot in 0..HIDDEN_STATES {
            state.nodes.push(
                serde_json::from_value(json!({
                    "id": format!("Hidden----{slot}"),
                    "shape": "roundedWithTitle",
                    "isGroup": true,
                    "parentId": slot.checked_sub(1).map(|parent| format!("Hidden----{parent}")),
                }))
                .unwrap(),
            );
        }
        state.nodes[0].parent_id = Some(format!("Hidden----{}", HIDDEN_STATES - 1));
        let input_policy = InputResourcePolicy::default()
            .with_limit(InputResourceLimitId::MaxModelNestingDepth, ALLOWED_DEPTH)
            .unwrap();
        let parsed = PresentationDiagram::try_from_frozen(
            metadata,
            model,
            context,
            &input_policy,
            &OperationControl::new(),
        )
        .unwrap()
        .expect("hidden note prefixes are not effective ancestors");
        let RenderSemanticModel::State(state) = parsed.model() else {
            panic!("expected State");
        };
        let render_policy = RenderResourcePolicy::interactive()
            .with_limit(ResourceLimitId::MaxModelNestingDepth, ALLOWED_DEPTH)
            .unwrap();
        StatePreparation {
            model: state,
            config: &parsed.metadata().effective_config,
            native_theme: None,
            canvas_background: None,
            measurer: &DeterministicTextMeasurer::default(),
            work_meter: &Arc::new(OperationWorkMeter::new(render_policy)),
        }
        .prepare_canonical(|style, _, _| {
            assert_eq!(style.containment().unwrap().parent_slot(0), None);
            Ok((
                serde_json::from_value(json!({"nodes": [], "edges": [], "clusters": []})).unwrap(),
                (),
            ))
        })
        .unwrap();
    }

    #[test]
    fn state_shoal_nested_positioned_note_uses_its_root_note_cluster() {
        let parsed = parse_shoal(
            "",
            "state Panel {\n  A --> B\n  note right of A : local\n}\n",
        );
        let session = RenderEnvironment::deterministic().begin_session().unwrap();
        let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
        let rendered = artifact
            .render_svg(&Default::default(), &Default::default())
            .unwrap();
        let svg = Document::parse(rendered.svg()).unwrap();
        let wrapper = svg
            .descendants()
            .find(|node| node.attribute("class") == Some("note-cluster"))
            .expect("positioned nested note should get the same wrapper as a root note");
        assert_eq!(wrapper.attribute("data-id"), Some("A----parent"));
        let clusters = wrapper.parent_element().unwrap();
        assert_eq!(clusters.attribute("class"), Some("clusters"));
        assert!(
            clusters
                .children()
                .any(|node| node.attribute("data-id") == Some("Panel"))
        );
        let root = clusters.parent_element().unwrap();
        assert_eq!(root.attribute("class"), Some("root"));
        assert!(root.attribute("transform").is_some());
        assert!(root.descendants().any(|node| {
            node.attribute("data-et") == Some("node")
                && node
                    .attribute("data-id")
                    .is_some_and(|id| id.starts_with("A----note-"))
        }));
    }

    #[test]
    fn state_structural_class_preparation_is_metered_and_reused() {
        use merman_model::presentation::PresentationConfig;
        use merman_render_core::resources::OperationWorkMeter;
        use merman_render_core::text::DeterministicTextMeasurer;
        use merman_render_graph::state::StatePreparation;
        use std::sync::Arc;

        let mut state = StateDiagramRenderModel::default();
        for slot in 0..32 {
            state.nodes.push(
                serde_json::from_value(json!({
                    "id": format!("S{slot}"), "shape": "rect"
                }))
                .unwrap(),
            );
        }
        state.style_classes.insert(
            "node".to_owned(),
            StateStyleClass {
                id: "node".to_owned(),
                styles: vec!["stroke-width:4px".to_owned(); 1024],
                text_styles: Vec::new(),
            },
        );
        for maximum in [8192, 48_000] {
            let policy = RenderResourcePolicy::interactive()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, maximum)
                .unwrap();
            let work = Arc::new(OperationWorkMeter::new(policy));
            let mut entered_solver = false;
            let prepared = StatePreparation {
                model: &state,
                config: &PresentationConfig::default(),
                native_theme: None,
                canvas_background: None,
                measurer: &DeterministicTextMeasurer::default(),
                work_meter: &work,
            }
            .prepare_canonical(|style, _, _| {
                entered_solver = true;
                let common = style.node(&state.nodes[0].id).unwrap();
                for node in &state.nodes {
                    assert!(std::ptr::eq(common, style.node(&node.id).unwrap()));
                }
                Ok((
                    serde_json::from_value(json!({"nodes":[], "edges":[], "clusters":[]})).unwrap(),
                    (),
                ))
            });
            if maximum == 8192 {
                assert!(!entered_solver);
                assert!(matches!(
                    prepared,
                    Err(Error::ResourceLimitExceeded(limit)) if limit.limit == "max_layout_work_units"
                ));
            } else {
                prepared.expect("a shared structural class should not be reapplied to every rect");
                assert!(entered_solver);
            }
        }
    }

    #[test]
    fn state_shoal_direct_rect_and_note_widths_match_painted_label_boxes() {
        for minimums in [[132.0, 96.0], [0.0, 0.0]] {
            let parsed = edit_state(
                parse_shoal(
                    "  htmlLabels: true\n  state: {minNodeWidth: 80}\n  flowchart: {padding: 8}\n",
                    "A\nnote right of A : N\n",
                ),
                |state| {
                    for node in &mut state.nodes {
                        node.min_width = match node.shape.as_str() {
                            "rect" => Some(minimums[0]),
                            "note" => Some(minimums[1]),
                            _ => None,
                        };
                    }
                },
            );
            let session = RenderEnvironment::deterministic()
                .begin_session_with_native_theme(compact_theme())
                .unwrap();
            let artifact = family::prepare(&parsed, &LayoutOptions::default(), session).unwrap();
            let layout = geometry(&artifact);
            let rendered = artifact
                .render_svg(&Default::default(), &Default::default())
                .unwrap();
            let svg = Document::parse(rendered.svg()).unwrap();
            let rect = layout.nodes.iter().find(|node| node.id == "A").unwrap();
            let note = layout
                .nodes
                .iter()
                .find(|node| node.id.starts_with("A----note-"))
                .unwrap();
            for (node, floor) in [rect, note].into_iter().zip(minimums) {
                let element = svg
                    .descendants()
                    .find(|element| element.attribute("data-id") == Some(node.id.as_str()))
                    .unwrap();
                let label_width = element
                    .descendants()
                    .find(|element| element.has_tag_name("foreignObject"))
                    .unwrap()
                    .attribute("width")
                    .unwrap()
                    .parse::<f64>()
                    .unwrap();
                if floor == 0.0 {
                    assert!(label_width > 0.0 && label_width < 80.0);
                } else {
                    assert!((label_width - floor).abs() < 1e-6);
                }
                assert!((node.width - label_width - 16.0).abs() < 1e-6);
            }
            assert!(note.x - note.width / 2.0 > rect.x + rect.width / 2.0);
        }
    }

    #[test]
    fn state_shoal_compact_natural_regions_preserve_explicit_root_rank_spacing() {
        use merman_core::presentation::SourcePresentationConfig;

        let source = "\
---
config:
  layout: shoal
  look: classic
  rankSpacing: 200
---
stateDiagram-v2
direction TB
Upstream --> Downstream
state Panel {
  A
  --
  B
}
";
        for (site, authored_rank, expected_gap) in [
            (json!({}), None, 40.8),
            (json!({"rankSpacing": 100}), Some(100.0), 100.0),
        ] {
            let parsed = MermaidEngine::new()
                .with_site_config(SourcePresentationConfig::from_value(site))
                .parse_diagram_for_render_model_sync(source, ParseOptions::strict())
                .unwrap()
                .unwrap()
                .into_presentation();
            let config = &parsed.metadata().effective_config;
            assert_eq!(config.as_value()["rankSpacing"].as_f64(), authored_rank);
            assert_eq!(
                config.explicit_config_owns_path("rankSpacing"),
                authored_rank.is_some()
            );
            let session = RenderEnvironment::deterministic()
                .begin_session_with_native_theme(compact_theme())
                .unwrap();
            let layout =
                geometry(&family::prepare(&parsed, &LayoutOptions::default(), session).unwrap());
            let node = |id| layout.nodes.iter().find(|node| node.id == id).unwrap();
            let (source, target) = (node("Upstream"), node("Downstream"));
            let rank_gap = target.y - source.y - (source.height + target.height) / 2.0;
            assert!(
                (rank_gap - expected_gap).abs() < 1e-6,
                "rank gap {rank_gap}, expected {expected_gap} with authored rank {authored_rank:?}"
            );
            assert!((node("A").y - node("B").y).abs() < 1e-6);
            assert!((node("A").x - node("B").x).abs() > 1.0);
        }
    }

    #[test]
    fn state_shoal_fit_width_regions_use_winning_compressed_padding() {
        let parsed = parse_shoal(
            "  htmlLabels: true\n  state: {minNodeWidth: 180}\n",
            "direction TB\nstate Panel {\n  A\n  --\n  B\n}\n",
        );
        let session = RenderEnvironment::deterministic()
            .begin_session_with_native_theme(compact_theme())
            .unwrap();
        let options = LayoutOptions::headless_svg_defaults()
            .with_adaptation(LayoutAdaptation::FitWidth)
            .with_container_size(180.0, 600.0);
        let layout = geometry(&family::prepare(&parsed, &options, session).unwrap());
        let panel = layout
            .clusters
            .iter()
            .find(|cluster| cluster.id == "Panel")
            .unwrap();
        let regions = layout
            .clusters
            .iter()
            .filter(|cluster| cluster.id != "Panel");
        let (mut top, mut bottom) = (f64::INFINITY, f64::NEG_INFINITY);
        for region in regions {
            assert!((region.padding - 8.0 * 0.6).abs() < 1e-6, "{region:?}");
            top = top.min(region.y - region.height / 2.0);
            bottom = bottom.max(region.y + region.height / 2.0);
        }
        assert!((panel.padding - 16.0 * 0.6).abs() < 1e-6, "{panel:?}");
        let title_bottom = panel.title_label.y + panel.title_label.height / 2.0;
        assert!(
            (top - title_bottom - panel.padding).abs() < 1e-6,
            "{layout:?}"
        );
        assert!(
            (panel.y + panel.height / 2.0 - bottom - panel.padding).abs() < 1e-6,
            "{layout:?}"
        );
    }
}
