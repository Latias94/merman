//! Parser-driven tests for shared model and presentation admission.

#[cfg(all(test, feature = "diagram-ishikawa"))]
use merman_model::families::ishikawa::IshikawaDiagramModel;
#[cfg(all(test, feature = "diagram-kanban", feature = "lean-presentation"))]
use merman_model::families::kanban::KanbanDiagramRenderModel;
#[cfg(all(test, feature = "diagram-requirement"))]
use merman_model::families::requirement::RequirementDiagramModel;
#[cfg(all(test, feature = "diagram-treemap"))]
use merman_model::families::treemap::TreemapDiagramModel;
#[cfg(all(test, feature = "lean-presentation"))]
use merman_model::presentation::RenderSemanticModel;

use merman_model::resources::*;

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(all(feature = "lean-presentation", feature = "lean-flowchart"))]
    use crate::presentation::SourcePresentationConfig;

    #[cfg(all(feature = "lean-presentation", feature = "lean-flowchart"))]
    fn deep_site_config(path: &str) -> crate::MermaidConfig {
        let mut value = serde_json::Value::Null;
        for _ in 0..5_000 {
            value = serde_json::Value::Array(vec![value]);
        }
        let mut config = crate::MermaidConfig::empty_object();
        config.set_value(path, value);
        crate::validate_untrusted_site_config(config.as_value()).unwrap();
        config
    }

    #[cfg(all(feature = "lean-presentation", feature = "lean-flowchart"))]
    fn assert_deep_site_value(mut value: &serde_json::Value) {
        for _ in 0..5_000 {
            let items = value.as_array().expect("nested site config array");
            assert_eq!(items.len(), 1);
            value = &items[0];
        }
        assert!(value.is_null());
    }

    #[cfg(all(feature = "lean-presentation", feature = "lean-flowchart"))]
    fn render_site_config(site: &crate::MermaidConfig) -> SourcePresentationConfig {
        SourcePresentationConfig::from_value(crate::json_value::clone_value_nonrecursive(
            site.as_value(),
        ))
    }

    #[test]
    #[cfg(all(feature = "lean-presentation", feature = "lean-flowchart"))]
    #[cfg(feature = "source-config")]
    fn deep_theme_override_survives_both_parse_paths() {
        let site = deep_site_config("themeVariables.k");
        let source = "flowchart TD\nA-->B";
        let engine = crate::MermaidEngine::new().with_site_config(render_site_config(&site));
        for input in [source, "%%{init: {theme: 'base'}}%%\nflowchart TD\nA-->B"] {
            let parsed = engine
                .parse_diagram_for_render_model_sync(input, crate::ParseOptions::strict())
                .unwrap()
                .unwrap();
            assert_deep_site_value(
                &parsed.metadata().effective_config.as_value()["themeVariables"]["k"],
            );
        }
        let parsed = crate::SemanticParser::new()
            .with_site_config(site)
            .parse_diagram_sync(source)
            .unwrap();
        assert_deep_site_value(&parsed.metadata.semantic_config.as_value()["themeVariables"]["k"]);
    }

    #[test]
    #[cfg(all(feature = "lean-presentation", feature = "lean-flowchart"))]
    fn deep_non_color_override_reports_a_theme_error_only_on_render_path() {
        let source = "flowchart TD\nA-->B";
        for theme in ["default", "base", "neo"] {
            let mut site = deep_site_config("themeVariables.primaryColor");
            site.set_value("theme", serde_json::Value::String(theme.to_owned()));
            let error = crate::MermaidEngine::new()
                .with_site_config(render_site_config(&site))
                .parse_diagram_for_render_model_sync(source, crate::ParseOptions::strict())
                .unwrap_err();
            assert!(
                matches!(error, crate::Error::ThemeColor(_)),
                "{theme}: {error}"
            );
            let parsed = crate::SemanticParser::new()
                .with_site_config(site)
                .parse_diagram_sync(source)
                .unwrap();
            assert_deep_site_value(
                &parsed.metadata.semantic_config.as_value()["themeVariables"]["primaryColor"],
            );
        }
    }

    #[test]
    #[cfg(all(feature = "lean-presentation", feature = "lean-flowchart"))]
    fn deep_layout_survives_root_and_scoped_appearance_selection() {
        for path in ["layout", "flowchart.layout"] {
            let site = deep_site_config(path);
            let source = "flowchart TD\nA-->B";
            let rendered = crate::MermaidEngine::new()
                .with_site_config(render_site_config(&site))
                .parse_diagram_for_render_model_sync(source, crate::ParseOptions::strict())
                .unwrap()
                .unwrap();
            let semantic = crate::SemanticParser::new()
                .with_site_config(site)
                .parse_diagram_sync(source)
                .unwrap();
            for config in [
                rendered.metadata().effective_config.as_value(),
                semantic.metadata.semantic_config.as_value(),
            ] {
                assert_deep_site_value(&config["layout"]);
                if path == "flowchart.layout" {
                    assert_deep_site_value(&config["flowchart"]["layout"]);
                }
            }
        }
    }

    #[test]
    fn iterative_json_complexity_matches_existing_serialized_shape() {
        for value in [
            serde_json::json!(null),
            serde_json::json!([]),
            serde_json::json!({"empty": [], "nested": {"name": ["value", {}]}}),
            serde_json::json!([1, "text", [[], {}]]),
        ] {
            assert_eq!(
                ModelComplexity::from_json(&value),
                ModelComplexity::from_serializable(&value),
            );
        }
    }

    #[test]
    #[cfg(feature = "compat-json")]
    fn generic_complexity_rejects_managed_json_depth_without_panicking() {
        let mut value = serde_json::Value::Null;
        for _ in 0..129 {
            value = serde_json::Value::Array(vec![value]);
        }
        let managed = crate::ManagedSemanticJson::from_value(value);
        assert_eq!(
            ModelComplexity::from_serializable(&managed),
            ModelComplexity::new(usize::MAX, usize::MAX, usize::MAX)
        );
    }

    #[test]
    #[cfg(feature = "lean-presentation")]
    fn custom_json_complexity_preserves_deep_payload_and_model_name() {
        let mut value = serde_json::json!("leaf");
        for _ in 0..5_000 {
            value = serde_json::Value::Array(vec![value]);
        }
        let model =
            RenderSemanticModel::CustomJson(crate::CustomJsonRenderModel::new("custom", value));
        assert_eq!(
            model_complexity_from_render_model(&model),
            ModelComplexity::new(5_000, 10, 4_999),
        );
        drop(model);
    }

    #[cfg(feature = "lean-flowchart")]
    #[test]
    fn constrained_policy_rejects_flowchart_cardinality() {
        let source = "flowchart TD\nA --> B";
        let parsed = crate::SemanticParser::new()
            .parse_diagram_sync(source)
            .unwrap();
        let policy = InputResourcePolicy::for_profile(ResourceProfile::Constrained)
            .with_limit(InputResourceLimitId::MaxModelItems, 2)
            .unwrap();
        let model_error = policy
            .check_model_complexity(model_complexity_from_semantic_model(&parsed.model))
            .unwrap_err();
        assert_eq!(model_error.limit, "max_model_items");

        #[cfg(feature = "lean-presentation")]
        {
            let parsed = crate::MermaidEngine::new()
                .parse_diagram_for_render_model_sync(source, crate::ParseOptions::strict())
                .unwrap()
                .unwrap();
            assert_eq!(
                policy
                    .check_model_complexity(model_complexity_from_render_model(parsed.model()))
                    .unwrap_err(),
                model_error
            );
        }
    }

    #[cfg(feature = "lean-flowchart")]
    #[test]
    #[cfg(feature = "css-styles")]
    fn flowchart_subgraph_vertex_css_is_charged_once_by_its_canonical_owner() {
        let source =
            "flowchart TD\nsubgraph G\n A\nend\nclass G base\nstyle G fill:#f00\nclass G hot\n";
        let parsed = crate::SemanticParser::new()
            .parse_diagram_sync(source)
            .unwrap();
        let crate::SemanticDiagramModel::Flowchart(model) = &parsed.model else {
            panic!("expected Flowchart model");
        };
        let complexity = FlowchartComplexity::from_model(model).as_model_complexity();
        let mut without_vertex_css = model.clone();
        without_vertex_css.subgraph_vertex_styles = Default::default();
        assert_eq!(
            complexity.text_bytes,
            FlowchartComplexity::from_model(&without_vertex_css)
                .as_model_complexity()
                .text_bytes
                + "G".len()
                + "hot".len()
                + "fill:#f00".len(),
        );
        let exact = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(
                InputResourceLimitId::MaxModelTextBytes,
                complexity.text_bytes,
            )
            .unwrap();
        exact
            .check_model_complexity(model_complexity_from_semantic_model(&parsed.model))
            .unwrap();
        let too_small = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(
                InputResourceLimitId::MaxModelTextBytes,
                complexity.text_bytes - 1,
            )
            .unwrap();
        let error = too_small
            .check_model_complexity(model_complexity_from_semantic_model(&parsed.model))
            .unwrap_err();
        assert_eq!(error.limit, "max_model_text_bytes");
        assert_eq!(error.actual, complexity.text_bytes);

        #[cfg(feature = "lean-presentation")]
        {
            let full = crate::MermaidEngine::new()
                .parse_diagram_for_render_model_sync(source, crate::ParseOptions::strict())
                .unwrap()
                .unwrap();
            assert_eq!(model_complexity_from_render_model(full.model()), complexity);
            assert_eq!(
                full.retained_render_context_bytes(),
                "G".len() + std::mem::size_of::<usize>(),
                "the presentation context retains only the group color ordinal, not another CSS owner",
            );
            assert_eq!(
                model_complexity_from_presentation(full.presentation()).text_bytes,
                complexity.text_bytes + full.retained_render_context_bytes(),
            );
        }
    }

    #[cfg(all(feature = "lean-flowchart", feature = "lean-presentation"))]
    #[test]
    fn parsed_flowchart_label_sources_are_charged_once_across_model_and_context() {
        let parsed = crate::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "flowchart LR\nA[\"&nbsp;entity&nbsp;\"] --> B\n",
                crate::ParseOptions::strict(),
            )
            .unwrap()
            .unwrap();
        let model_complexity = model_complexity_from_render_model(parsed.model());
        let RenderSemanticModel::Flowchart(model) = parsed.model() else {
            panic!("expected Flowchart model");
        };
        let mut without_sources = model.clone();
        without_sources.label_sources = Default::default();
        assert_eq!(
            model_complexity.text_bytes,
            FlowchartComplexity::from_model(&without_sources)
                .as_model_complexity()
                .text_bytes
                + model.label_sources.retained_bytes(),
        );
        assert_eq!(parsed.retained_render_context_bytes(), 0);
        assert_eq!(
            model_complexity_from_presentation(parsed.presentation()),
            model_complexity
        );

        let policy = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(
                InputResourceLimitId::MaxModelTextBytes,
                model_complexity.text_bytes,
            )
            .unwrap();
        policy
            .check_model_complexity(model_complexity_from_render_model(parsed.model()))
            .expect("the public model alone fits its exact text budget");
        policy
            .check_model_complexity(model_complexity_from_presentation(parsed.presentation()))
            .expect("the paired context shares the model's source allocation");
        let error = policy
            .with_limit(
                InputResourceLimitId::MaxModelTextBytes,
                model_complexity.text_bytes - 1,
            )
            .unwrap()
            .check_model_complexity(model_complexity_from_presentation(parsed.presentation()))
            .unwrap_err();
        assert_eq!(error.limit, "max_model_text_bytes");
        assert_eq!(error.actual, model_complexity.text_bytes);
    }

    #[cfg(feature = "lean-sequence")]
    #[test]
    fn sequence_complexity_bounds_messages_and_nested_frames() {
        let source = if cfg!(feature = "css-styles") {
            "sequenceDiagram\nloop outer\nrect rgb(240,240,240)\nA->>B: hi\nend\nend"
        } else {
            "sequenceDiagram\nloop outer\nloop inner\nA->>B: hi\nend\nend"
        };
        let parsed = crate::SemanticParser::new()
            .parse_diagram_sync(source)
            .unwrap();
        let crate::SemanticDiagramModel::Sequence(model) = &parsed.model else {
            panic!("expected Sequence model");
        };
        let complexity = SequenceComplexity::from_model(model);
        assert_eq!(complexity.block_depth, 2);
        assert_eq!(complexity.messages, model.messages.len());

        let policy = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(InputResourceLimitId::MaxModelNestingDepth, 1)
            .unwrap();
        let error = policy
            .check_model_complexity(model_complexity_from_semantic_model(&parsed.model))
            .unwrap_err();
        assert_eq!(error.limit, "max_model_nesting_depth");
        assert_eq!(error.actual, 2);
        assert_eq!(error.max, 1);

        #[cfg(feature = "lean-presentation")]
        {
            let parsed = crate::MermaidEngine::new()
                .parse_diagram_for_render_model_sync(source, crate::ParseOptions::strict())
                .unwrap()
                .unwrap();
            assert_eq!(
                policy
                    .check_model_complexity(model_complexity_from_render_model(parsed.model()))
                    .unwrap_err(),
                error
            );
        }
    }

    #[cfg(feature = "lean-sequence")]
    #[test]
    fn sequence_complexity_counts_arbitrary_json_items_and_depth_iteratively() {
        let mut parsed = crate::SemanticParser::new()
            .parse_diagram_sync("sequenceDiagram\nparticipant A")
            .unwrap();
        let crate::SemanticDiagramModel::Sequence(model) = &mut parsed.model else {
            panic!("expected Sequence model");
        };
        let mut nested = serde_json::Value::Null;
        for _ in 0..300 {
            nested = serde_json::Value::Array(vec![nested]);
        }
        model
            .actors
            .get_mut("A")
            .unwrap()
            .properties
            .insert("payload".to_string(), nested);

        let complexity = SequenceComplexity::from_model(model);
        assert_eq!(complexity.nesting_depth, 304);
        assert_eq!(complexity.items, 302);

        let exact = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(
                InputResourceLimitId::MaxModelNestingDepth,
                complexity.nesting_depth,
            )
            .unwrap();
        exact
            .check_model_complexity(model_complexity_from_semantic_model(&parsed.model))
            .expect("the exact JSON depth boundary should pass");

        let below = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(
                InputResourceLimitId::MaxModelNestingDepth,
                complexity.nesting_depth - 1,
            )
            .unwrap();
        let error = below
            .check_model_complexity(model_complexity_from_semantic_model(&parsed.model))
            .expect_err("the N-1 JSON depth boundary should fail");
        assert_eq!(error.limit, "max_model_nesting_depth");
        assert_eq!(error.actual, complexity.nesting_depth);
        assert_eq!(error.max, complexity.nesting_depth - 1);

        #[cfg(feature = "lean-presentation")]
        {
            let crate::SemanticDiagramModel::Sequence(model) = parsed.model else {
                panic!("expected Sequence model");
            };
            let render_model = RenderSemanticModel::Sequence(model);
            exact
                .check_model_complexity(model_complexity_from_render_model(&render_model))
                .expect("the exact JSON depth boundary should pass");
            assert_eq!(
                below
                    .check_model_complexity(model_complexity_from_render_model(&render_model))
                    .unwrap_err(),
                error
            );
        }
    }

    #[cfg(feature = "diagram-state")]
    #[test]
    fn state_complexity_bounds_semantic_nesting_in_flat_documents() {
        for depth in [32, 130] {
            let mut source = String::from("stateDiagram-v2\n");
            for index in 0..depth {
                source.push_str(&format!("state S{index} {{\n"));
            }
            source.push_str("Leaf\n");
            for _ in 0..depth {
                source.push_str("}\n");
            }
            let parsed = crate::SemanticParser::new()
                .parse_diagram_sync(&source)
                .unwrap();
            let complexity = model_complexity_from_semantic_model(&parsed.model);
            assert_eq!(complexity.nesting_depth, depth);
            let exact = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
                .with_limit(InputResourceLimitId::MaxModelNestingDepth, depth)
                .unwrap();
            exact
                .check_model_complexity(model_complexity_from_semantic_model(&parsed.model))
                .unwrap();
            let below = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
                .with_limit(InputResourceLimitId::MaxModelNestingDepth, depth - 1)
                .unwrap();
            let error = below
                .check_model_complexity(model_complexity_from_semantic_model(&parsed.model))
                .unwrap_err();
            assert_eq!(error.limit, "max_model_nesting_depth");
            assert_eq!(error.actual, depth);
            assert_eq!(error.max, depth - 1);

            #[cfg(feature = "lean-presentation")]
            {
                let full = crate::MermaidEngine::new()
                    .parse_diagram_for_render_model_sync(&source, crate::ParseOptions::strict())
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    below
                        .check_model_complexity(model_complexity_from_render_model(full.model()))
                        .unwrap_err()
                        .limit,
                    "max_model_nesting_depth"
                );
            }
        }
    }

    #[cfg(all(feature = "diagram-mindmap", feature = "lean-presentation"))]
    #[test]
    fn mindmap_model_limits_cover_pre_layout_cardinality_and_labels() {
        let constrained = InputResourcePolicy::for_profile(ResourceProfile::Constrained);
        assert_eq!(
            constrained.value(InputResourceLimitId::MaxModelItems),
            Some(16_000)
        );

        let parsed = crate::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "mindmap\n  Root\n    First child\n    Second child\n",
                crate::ParseOptions::strict(),
            )
            .unwrap()
            .unwrap();
        let RenderSemanticModel::Mindmap(model) = parsed.model() else {
            panic!("expected Mindmap model");
        };
        let complexity = MindmapComplexity::from_model(model);
        assert_eq!(complexity.nodes, 3);
        assert_eq!(complexity.edges, 2);
        assert!(complexity.label_bytes >= "RootFirst childSecond child".len());

        for (id, max, expected_limit) in [
            (InputResourceLimitId::MaxModelItems, 4, "max_model_items"),
            (
                InputResourceLimitId::MaxModelTextBytes,
                1,
                "max_model_text_bytes",
            ),
        ] {
            let error = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
                .with_limit(id, max)
                .unwrap()
                .check_model_complexity(model_complexity_from_render_model(parsed.model()))
                .unwrap_err();
            assert_eq!(error.phase, InputResourceLimitPhase::Model);
            assert_eq!(error.limit, expected_limit);
        }
    }

    #[cfg(all(
        feature = "lean-presentation",
        any(
            feature = "diagram-kanban",
            feature = "diagram-radar",
            feature = "diagram-requirement"
        )
    ))]
    #[test]
    fn generic_model_budget_covers_new_family_models_without_family_knobs() {
        let models = [
            #[cfg(feature = "diagram-kanban")]
            RenderSemanticModel::Kanban(merman_model::families::kanban::KanbanDiagramRenderModel {
                nodes: vec![crate::diagrams::kanban::KanbanRenderNode::new(
                    "todo", "Todo",
                )],
            }),
            #[cfg(feature = "diagram-radar")]
            RenderSemanticModel::Radar(merman_model::families::radar::RadarDiagramModel {
                axes: vec![merman_model::families::radar::RadarAxis {
                    name: "speed".to_string(),
                    label: "Speed".to_string(),
                }],
                ..Default::default()
            }),
            #[cfg(feature = "diagram-requirement")]
            RenderSemanticModel::Requirement(RequirementDiagramModel {
                direction: "TB".to_string(),
                requirements: vec![crate::diagrams::requirement::RequirementNode {
                    name: "R1".to_string(),
                    node_type: "requirement".to_string(),
                    requirement_id: "1".to_string(),
                    text: "Must render".to_string(),
                    risk: "Low".to_string(),
                    verify_method: "Test".to_string(),
                    css_styles: Vec::new(),
                    classes: Vec::new(),
                }],
                acc_title: None,
                acc_descr: None,
                elements: Vec::new(),
                relationships: Vec::new(),
                classes: Default::default(),
            }),
        ];
        for model in models {
            let error = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
                .with_limit(InputResourceLimitId::MaxModelTextBytes, 1)
                .unwrap()
                .check_model_complexity(model_complexity_from_render_model(&model))
                .unwrap_err();
            assert_eq!(error.limit, "max_model_text_bytes");
        }
    }

    #[cfg(all(feature = "diagram-kanban", feature = "lean-presentation"))]
    #[test]
    fn kanban_complexity_accounts_for_parent_chain_depth_without_quadratic_scans() {
        let root = KanbanDiagramRenderModel {
            nodes: ["section", "lane", "card"]
                .into_iter()
                .enumerate()
                .map(|(index, id)| {
                    let mut node =
                        crate::diagrams::kanban::KanbanRenderNode::new(id, format!("Node {id}"));
                    if index > 0 {
                        node.parent_id = Some(["section", "lane"][index - 1].to_string());
                    }
                    node
                })
                .collect(),
        };

        assert_eq!(model_complexity_from_kanban(&root).nesting_depth, 3);
    }

    #[cfg(all(feature = "diagram-gantt", feature = "lean-presentation"))]
    #[test]
    fn gantt_full_wrappers_preserve_static_field_resource_accounting() {
        use crate::diagrams::gantt::{
            GanttDiagramModel, GanttDiagramRenderModel, GanttRenderTask, GanttTask,
        };

        let empty = RenderSemanticModel::Gantt(GanttDiagramRenderModel::default());
        let complexity = model_complexity_from_render_model(&empty);
        assert_eq!(complexity.items, 1);
        assert_eq!(complexity.text_bytes, 0);
        InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(InputResourceLimitId::MaxModelItems, 1)
            .unwrap()
            .check_model_complexity(model_complexity_from_render_model(&empty))
            .unwrap();

        let task = GanttRenderTask {
            semantic: GanttTask {
                id: "build".to_string(),
                task: "Build".to_string(),
                ..Default::default()
            },
            render_end_ms: Some(42),
        };
        let expected = ModelComplexity::from_serializable(&GanttDiagramModel {
            tasks: vec![task.semantic.clone()],
            ..Default::default()
        });
        let mut full = GanttDiagramRenderModel::default();
        full.tasks.push(task);
        let full = RenderSemanticModel::Gantt(full);
        assert_eq!(model_complexity_from_render_model(&full), expected);
        InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(InputResourceLimitId::MaxModelItems, expected.items)
            .unwrap()
            .check_model_complexity(model_complexity_from_render_model(&full))
            .unwrap();
    }

    #[cfg(feature = "diagram-class")]
    #[test]
    fn class_semantic_complexity_counts_raw_namespace_depth() {
        let namespace = (0..20)
            .map(|index| format!("n{index}"))
            .collect::<Vec<_>>()
            .join(".");
        let source = format!("classDiagram\nnamespace {namespace} {{\nclass Service\n}}\n");
        let parsed = crate::SemanticParser::new()
            .parse_diagram_sync(&source)
            .unwrap();
        let complexity = model_complexity_from_semantic_model(&parsed.model);
        assert_eq!(complexity.nesting_depth, 20);
        let error = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(InputResourceLimitId::MaxModelNestingDepth, 19)
            .unwrap()
            .check_model_complexity(model_complexity_from_semantic_model(&parsed.model))
            .unwrap_err();
        assert_eq!(error.limit, "max_model_nesting_depth");
        assert_eq!(error.actual, 20);
    }

    #[cfg(all(feature = "diagram-class", feature = "lean-presentation"))]
    #[test]
    fn class_full_complexity_preserves_projection_and_charges_owned_text_once() {
        let source = concat!(
            "%%{init: {\"class\":{\"hierarchicalNamespaces\":false}}}%%\n",
            "classDiagram\nnamespace A.B {\nclass Service\nnote \"namespace note\"\n}\n",
            "class note0\nclass interface0\nIService ()-- Service\n",
        );
        let parsed = crate::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(source, crate::ParseOptions::strict())
            .unwrap()
            .unwrap();
        let RenderSemanticModel::Class(model) = parsed.model() else {
            panic!("Class model");
        };
        let projected = ClassComplexity::from_model(model);
        assert_eq!(projected.nodes, 6);
        assert_eq!(projected.edges, 1);
        assert_eq!(projected.namespaces, 1);
        assert_eq!(projected.namespace_depth, 1);
        let canonical_text = ModelComplexity::from_serializable(model.model()).text_bytes;
        // The published DOM ordinals, collapsed membership and collision remaps own 194 bytes.
        assert_eq!(
            model_complexity_from_render_model(parsed.model()).text_bytes,
            canonical_text + 194
        );
        let exact_text = model_complexity_from_presentation(parsed.presentation()).text_bytes;
        let policy = InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput);
        policy
            .with_limit(InputResourceLimitId::MaxModelTextBytes, exact_text)
            .unwrap()
            .check_model_complexity(model_complexity_from_presentation(parsed.presentation()))
            .unwrap();
        let error = policy
            .with_limit(InputResourceLimitId::MaxModelTextBytes, exact_text - 1)
            .unwrap()
            .check_model_complexity(model_complexity_from_presentation(parsed.presentation()))
            .unwrap_err();
        assert_eq!(error.limit, "max_model_text_bytes");
        assert_eq!(error.actual, exact_text);
    }

    #[cfg(all(feature = "diagram-xychart", feature = "lean-presentation"))]
    #[test]
    fn xychart_full_wrapper_preserves_static_field_resource_accounting() {
        let parsed = crate::MermaidEngine::new()
            .parse_diagram_for_render_model_sync(
                "xychart-beta\nx-axis [a, b]\nbar [1, 2]\n",
                crate::ParseOptions::strict(),
            )
            .unwrap()
            .unwrap();
        let RenderSemanticModel::XyChart(model) = parsed.model() else {
            panic!("XYChart model")
        };
        let expected = ModelComplexity::from_serializable(&model.semantic);
        assert_eq!(model_complexity_from_render_model(parsed.model()), expected);
        InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
            .with_limit(InputResourceLimitId::MaxModelItems, expected.items)
            .unwrap()
            .check_model_complexity(model_complexity_from_render_model(parsed.model()))
            .unwrap();
    }

    #[cfg(feature = "diagram-kanban")]
    #[test]
    fn kanban_semantic_limits_count_arbitrary_metadata_iteratively() {
        use crate::diagrams::kanban::KanbanNodeModel;

        for depth in [32usize, 130] {
            let mut value = serde_json::Value::String("payload".to_string());
            for _ in 0..depth {
                value = serde_json::Value::Array(vec![value]);
            }
            let value = serde_json::Value::Object(serde_json::Map::from_iter([(
                "custom".to_string(),
                value,
            )]));
            let model = merman_model::families::kanban::KanbanDiagramModel {
                nodes: vec![KanbanNodeModel {
                    id: "card".to_string(),
                    label: String::new(),
                    level: 0,
                    node_type: 0,
                    span: crate::SourceSpan::new(0, 0),
                    is_group: false,
                    parent_id: None,
                    ticket: None,
                    priority: None,
                    assigned: None,
                    icon: None,
                    css_classes: None,
                    shape: None,
                    metadata: Some(value.into()),
                }],
            };
            let complexity = model_complexity_from_kanban_semantic(&model);
            assert_eq!(complexity.items, depth + 2);
            assert_eq!(complexity.text_bytes, 17);
            assert_eq!(complexity.nesting_depth, depth + 1);
            InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
                .with_limit(InputResourceLimitId::MaxModelNestingDepth, depth + 1)
                .unwrap()
                .check_model_complexity(complexity)
                .unwrap();
            assert!(
                InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
                    .with_limit(InputResourceLimitId::MaxModelNestingDepth, depth)
                    .unwrap()
                    .check_model_complexity(complexity)
                    .is_err()
            );
        }
    }

    #[cfg(feature = "diagram-treemap")]
    #[test]
    fn treemap_limits_include_arbitrary_value_nesting() {
        for depth in [32usize, 130] {
            let mut value = serde_json::Value::Null;
            for _ in 0..depth {
                value = serde_json::Value::Array(vec![value]);
            }
            let model = TreemapDiagramModel {
                root: crate::diagrams::treemap::TreemapNode {
                    value: Some(value.into()),
                    ..Default::default()
                },
                ..Default::default()
            };
            let complexity = TreemapComplexity::from_model(&model).as_model_complexity();
            assert_eq!(complexity.nesting_depth, depth);
            InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
                .with_limit(InputResourceLimitId::MaxModelNestingDepth, depth)
                .unwrap()
                .check_model_complexity(complexity)
                .unwrap();
            assert!(
                InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput)
                    .with_limit(InputResourceLimitId::MaxModelNestingDepth, depth - 1)
                    .unwrap()
                    .check_model_complexity(complexity)
                    .is_err()
            );
            #[cfg(feature = "lean-presentation")]
            {
                let full =
                    crate::diagrams::treemap::TreemapDiagramRenderModel::from_semantic_model(model);
                assert_eq!(
                    TreemapComplexity::from_render_model(&full).as_model_complexity(),
                    complexity
                );
            }
        }
    }

    #[cfg(feature = "diagram-treemap")]
    #[test]
    fn treemap_complexity_handles_deep_typed_trees_without_serde_recursion() {
        let mut nodes = vec![crate::diagrams::treemap::TreemapNode {
            name: "leaf".to_string(),
            ..Default::default()
        }];
        for index in (0..1_500).rev() {
            nodes.push(crate::diagrams::treemap::TreemapNode {
                name: format!("section{index}"),
                children: Some(vec![nodes.len() - 1]),
                ..Default::default()
            });
        }
        let model = TreemapDiagramModel {
            root: nodes.pop().unwrap(),
            nodes,
            ..Default::default()
        };

        let complexity = TreemapComplexity::from_model(&model);

        assert_eq!(complexity.nodes, 1_501);
        assert_eq!(complexity.nesting_depth, 1_500);
        assert!(complexity.label_bytes >= "leaf".len());
    }

    #[cfg(all(feature = "diagram-treemap", feature = "lean-presentation"))]
    #[test]
    fn treemap_complexity_counts_reachable_presentation_overrides_only_for_full_models() {
        use crate::diagrams::treemap::{TreemapDiagramRenderModel, TreemapNode};

        let mut model = TreemapDiagramRenderModel::from_semantic_model(TreemapDiagramModel {
            root: TreemapNode {
                children: Some(vec![0]),
                ..Default::default()
            },
            nodes: vec![TreemapNode::default(), TreemapNode::default()],
            ..Default::default()
        });
        model.visuals.root_styles = Some(vec!["fill:red".to_string()]);
        model.visuals.node_styles = vec![
            Some(vec!["stroke:blue".to_string()]),
            Some(vec!["font-size:99px".to_string()]),
        ];
        let semantic = TreemapComplexity::from_model(&model.semantic);
        let full = TreemapComplexity::from_render_model(&model);

        assert_eq!(full.nodes, semantic.nodes);
        assert_eq!(full.nesting_depth, semantic.nesting_depth);
        assert_eq!(full.label_bytes, semantic.label_bytes + 19);
    }

    #[cfg(feature = "diagram-block")]
    #[test]
    fn block_semantic_complexity_retains_logical_nesting_after_flattening() {
        for depth in [32usize, 130] {
            let mut source = String::from("block\n");
            for index in 0..depth {
                source.push_str(&format!("block:G{index}\n"));
            }
            source.push_str("A\n");
            for _ in 0..depth {
                source.push_str("end\n");
            }
            let parsed = crate::SemanticParser::new()
                .parse_diagram_sync(&source)
                .unwrap();
            let complexity = model_complexity_from_semantic_model(&parsed.model);

            assert_eq!(complexity.nesting_depth, depth + 1);
        }
    }

    #[cfg(feature = "diagram-ishikawa")]
    #[test]
    fn ishikawa_complexity_handles_deep_typed_trees_without_serde_recursion() {
        let mut nodes = vec![crate::diagrams::ishikawa::IshikawaNode {
            text: "leaf".to_string(),
            children: Vec::new(),
        }];
        for index in (0..1_500).rev() {
            nodes.push(crate::diagrams::ishikawa::IshikawaNode {
                text: format!("cause{index}"),
                children: vec![nodes.len() - 1],
            });
        }
        let model = IshikawaDiagramModel {
            root: Some(nodes.len() - 1),
            nodes,
            ..Default::default()
        };

        let complexity = IshikawaComplexity::from_model(&model);

        assert_eq!(complexity.nodes, 1_501);
        assert_eq!(complexity.nesting_depth, 1_500);
        assert!(complexity.label_bytes >= "leaf".len());
    }
}
