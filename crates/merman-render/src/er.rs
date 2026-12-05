use crate::Result;
#[cfg(feature = "layout-shoal-flat")]
use crate::graph_layout::canonical::CanonicalRoutes;
#[cfg(feature = "layout-shoal-flat")]
use crate::layout_backend::GraphLayoutBackend;
use crate::layout_backend::rootless_layout_providers;
use crate::model::ErDiagramLayout;
#[cfg(feature = "layout-shoal-flat")]
use merman_model::families::er::ErSubgraph;
use merman_model::{families::er::ErDiagramModel, presentation::PresentationConfig};
use merman_render_graph::er::{ErPreparation, ErRoutePlan};

#[cfg(feature = "layout-shoal-flat")]
mod shoal;
#[cfg(feature = "layout-shoal-flat")]
pub(crate) mod topology;

#[cfg(any(all(test, feature = "all-diagrams"), feature = "layout-shoal-flat"))]
pub(crate) use merman_render_graph::er::ErCssBinding;
pub(crate) use merman_render_graph::er::ErEntityThemePlan;
#[cfg(feature = "layout-shoal-flat")]
use merman_render_graph::er::{
    ErLayoutSettings, ErPreparedLabels, ErPreparedRelationshipLabel, er_marker_id,
    er_subgraph_title_metrics,
};

#[derive(Debug)]
pub(crate) enum ErRoutes {
    Prepared(ErRoutePlan),
    #[cfg(feature = "layout-shoal-flat")]
    Canonical(Box<CanonicalRoutes>),
}

#[cfg(feature = "layout-shoal-flat")]
impl ErRoutes {
    pub(crate) fn placement(&self) -> Option<&crate::layout_frame::GraphPlacement> {
        match self {
            Self::Prepared(_) => None,
            Self::Canonical(routes) => Some(&routes.placement),
        }
    }
}

pub(crate) fn prepare_er_diagram(
    model: &ErDiagramModel,
    config: &PresentationConfig,
    execution: &crate::LayoutExecution<'_>,
) -> Result<(ErDiagramLayout, ErRoutes, ErEntityThemePlan)> {
    let backend = execution.layout_backend();
    let session = execution.family.session();
    let measurer = execution.text_measurer();
    let preparation = ErPreparation {
        model,
        config,
        native_theme: execution.native_family_theme(),
        canvas_background: session.canvas_background(),
        measurer,
        work_meter: session.work_meter(),
    };
    #[cfg(feature = "layout-shoal-flat")]
    if backend == GraphLayoutBackend::Shoal {
        return preparation.prepare_canonical(|settings, labels, work| {
            shoal::layout(
                model,
                measurer,
                settings,
                labels,
                crate::config::config_diagram_look(config.as_config()).is_neo(),
                Some(execution),
                work,
            )
        });
    }

    preparation
        .prepare_noncanonical(backend, rootless_layout_providers(Some(session)))
        .map(|(layout, routes, theme)| (layout, ErRoutes::Prepared(routes), theme))
}

#[cfg(all(test, feature = "layout-shoal"))]
mod tests {
    use crate::resources::OperationWorkMeter;
    use crate::text::{DeterministicTextMeasurer, TextMeasurer, TextMetrics, TextStyle};
    use merman_model::{
        MermaidConfig, OperationControl,
        families::er::{ErDiagramModel, ErEntity, ErRelationship, ErSubgraph},
        presentation::PresentationConfig,
        resources::InputResourcePolicy,
    };

    fn er_resource_model() -> ErDiagramModel {
        let mut model = ErDiagramModel::default();
        model.entities.insert(
            "A".into(),
            ErEntity {
                id: "A".into(),
                label: "AB".into(),
                css_styles: vec!["font-size:32px".into(), "font-style:italic".into()],
                ..Default::default()
            },
        );
        model
    }

    #[test]
    fn er_shoal_uses_the_cumulative_budget_and_releases_labels_on_failure() {
        use crate::resources::{RenderResourcePolicy, ResourceLimitId};
        use std::sync::Arc;

        let mut model = er_resource_model();
        model.subgraphs.push(ErSubgraph {
            id: "g".into(),
            title: "Group title".into(),
            label_type: "string".into(),
            nodes: vec!["A".into()],
            ..Default::default()
        });
        model.relationships.push(ErRelationship {
            entity_a: "g".into(),
            entity_b: "A".into(),
            role_a: "relationship".into(),
            ..Default::default()
        });
        let config = PresentationConfig::from_config_controlled(
            MermaidConfig::from_value(serde_json::json!({"layout": "shoal", "htmlLabels": false})),
            &InputResourcePolicy::default(),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap();
        let prepare = |measurer: &dyn TextMeasurer, meter: &Arc<OperationWorkMeter>| {
            super::ErPreparation {
                model: &model,
                config: &config,
                native_theme: None,
                canvas_background: None,
                measurer,
                work_meter: meter,
            }
            .prepare_canonical(|settings, labels, work| {
                super::shoal::layout(&model, measurer, settings, labels, false, None, work)
            })
        };
        let standard = DeterministicTextMeasurer::default();
        let policy = RenderResourcePolicy::unbounded_for_trusted_input();
        let meter = Arc::new(OperationWorkMeter::new(policy));
        let prepared = prepare(&standard, &meter).expect("Shoal ER layout");
        assert!(matches!(prepared.1, super::ErRoutes::Canonical(_)));
        let required = meter.used();
        drop(prepared);

        let meter = Arc::new(OperationWorkMeter::new(
            policy
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, required)
                .unwrap(),
        ));
        meter.charge(1).unwrap();
        let error = prepare(&standard, &meter).expect_err("layout also counts prior work");
        assert!(matches!(
            error,
            crate::Error::ResourceLimitExceeded(ref error)
                if error.limit == "max_layout_work_units"
        ));
        assert_eq!(meter.prepared_text_retained_bytes(), 0);

        struct CancellingTitle(OperationControl);
        impl TextMeasurer for CancellingTitle {
            fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
                if text.contains("Group") {
                    self.0.cancel();
                }
                DeterministicTextMeasurer::default().measure(text, style)
            }
        }
        let control = OperationControl::new();
        let meter = Arc::new(OperationWorkMeter::new_with_control(
            policy,
            control.clone(),
        ));
        let error = prepare(&CancellingTitle(control), &meter)
            .expect_err("cancelling during title measurement aborts the layout");
        assert!(matches!(error, crate::Error::Cancelled(_)));
        assert!(meter.prepared_text_retained_bytes_peak() > 0);
        assert_eq!(meter.prepared_text_retained_bytes(), 0);
    }
}

#[cfg(all(test, feature = "layout-dagre"))]
mod native_theme_tests {
    use merman_core::{MermaidEngine, ParseOptions};

    use crate::environment::RenderEnvironment;
    use crate::svg::{SvgDebugOptions, SvgRenderOptions};
    use crate::theme::{NativeTheme, ThemeCompiler};
    use crate::{LayoutOptions, family};

    #[test]
    fn native_theme_v2_er_uses_table_roles_and_relationship_background() {
        let theme = ThemeCompiler::new().compile_json(br##"{
            "schema_version":2,"extends":"paper",
            "roles":{"surface.node":"#EEEEEE","surface.emphasis":"#345678","surface.container":"#DFEBFC","stroke.connector":"#123456"},
            "typography":{"mono":["Attribute Mono","monospace"]},
            "form":{"radius":6,"edge_label_bg":"canvas","edge_style":"straight"}
        }"##, None).unwrap();
        let environment = RenderEnvironment::deterministic();
        for html in [false, true] {
            let source = format!(
                "---\nconfig:\n  htmlLabels: {html}\n---\nerDiagram\nORDER ||--o{{ LINE : contains\nLINE {{\n  string sku\n  int quantity\n}}\n"
            );
            let parsed = MermaidEngine::new()
                .parse_diagram_for_render_model_sync(&source, ParseOptions::strict())
                .unwrap()
                .unwrap();
            let prepared = family::prepare(
                parsed.presentation(),
                &LayoutOptions::default(),
                environment
                    .begin_session_with_native_theme(NativeTheme::new(theme.clone()))
                    .unwrap()
                    .with_canvas_background(crate::theme::Color::rgb(250, 251, 252)),
            )
            .unwrap();
            let render = prepared
                .render_svg(&SvgRenderOptions::default(), &SvgDebugOptions::default())
                .unwrap();
            let dom = roxmltree::Document::parse(render.svg()).unwrap();
            for (class, fill) in [
                ("er-native-header", "#345678"),
                ("row-rect-odd", "#EEEEEE"),
                ("row-rect-even", "#DFEBFC"),
            ] {
                assert!(
                    dom.descendants()
                        .any(|node| node.attribute("class") == Some(class)
                            && node
                                .attribute("style")
                                .is_some_and(|style| style.contains(fill))),
                    "missing {class} fill"
                );
            }
            let css = dom
                .descendants()
                .find(|node| node.has_tag_name("style"))
                .unwrap()
                .text()
                .unwrap();
            assert!(
                css.contains(".label.attribute-type{font-family:\"Attribute Mono\", monospace;")
            );
            assert!(css.contains(".labelBkg{background-color:#FAFBFC;}"));
            assert!(css.contains(".edgeLabel .label rect{fill:#FAFBFC;}"));
            assert!(dom.descendants().any(|node| {
                node.attribute("marker-end")
                    .is_some_and(|marker| marker.contains("zeroOrMore"))
            }));
        }
    }
}
