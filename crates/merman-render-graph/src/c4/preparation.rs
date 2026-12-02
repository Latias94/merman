use euclid::default::Size2D;
use merman_model::{families::c4::C4DiagramModel, presentation::PresentationConfig};
use merman_render_core::{Result, resources::OperationWorkMeter, text::TextMeasurer};
use merman_theme_contract::v2::FamilyTheme;
use serde_json::Value;

use super::{
    C4ClusterThemePlan, C4DiagramLayout, C4TypographyThemePlan, layout::layout_c4_diagram_typed,
    text_paint::C4TextPaintPlan,
};

/// C4 layout and the resolved paint needed by the SVG writer.
#[derive(Debug)]
pub struct C4PreparedArtifact {
    layout: C4DiagramLayout,
    pub(super) typography_theme: C4TypographyThemePlan,
    pub(super) cluster_theme: C4ClusterThemePlan,
    pub(super) text_paint: C4TextPaintPlan,
}

impl C4PreparedArtifact {
    pub const fn layout(&self) -> &C4DiagramLayout {
        &self.layout
    }
}

/// Operation inputs shared by the built-in grid and canonical C4 layout providers.
pub struct C4Preparation<'a> {
    pub model: &'a C4DiagramModel,
    pub config: &'a PresentationConfig,
    pub native_theme: Option<&'a FamilyTheme>,
    pub measurer: &'a dyn TextMeasurer,
    pub container: Size2D<f64>,
    pub screen_available_width: Option<f64>,
    pub work_meter: &'a OperationWorkMeter,
}

impl C4Preparation<'_> {
    pub fn prepare_grid(self) -> Result<C4PreparedArtifact> {
        let (artifact, ()) = self.prepare(false, |_, typography_theme, cluster| {
            let layout = layout_c4_diagram_typed(&self, typography_theme, cluster.tree())?;
            Ok((layout, ()))
        })?;
        Ok(artifact)
    }

    #[cfg(feature = "layout-shoal")]
    pub fn prepare_canonical<Routes>(
        self,
        solve: impl FnOnce(
            &Value,
            &C4TypographyThemePlan,
            &C4ClusterThemePlan,
        ) -> Result<(C4DiagramLayout, Routes)>,
    ) -> Result<(C4PreparedArtifact, Routes)> {
        self.prepare(true, solve)
    }

    fn prepare<Routes>(
        &self,
        uses_shoal: bool,
        solve: impl FnOnce(
            &Value,
            &C4TypographyThemePlan,
            &C4ClusterThemePlan,
        ) -> Result<(C4DiagramLayout, Routes)>,
    ) -> Result<(C4PreparedArtifact, Routes)> {
        let mut typography_theme =
            C4TypographyThemePlan::resolve(self.native_theme, self.config, self.model);
        let cluster_theme = C4ClusterThemePlan::resolve(
            self.native_theme,
            self.model,
            self.config,
            uses_shoal,
            self.work_meter,
        )?;
        let config = self.config.as_value();
        let (layout, routes) = solve(config, &typography_theme, &cluster_theme)?;
        let text_paint = C4TextPaintPlan::prepare(
            self.model,
            &layout,
            &mut typography_theme,
            self.config,
            uses_shoal,
        )?;
        Ok((
            C4PreparedArtifact {
                layout,
                typography_theme,
                cluster_theme,
                text_paint,
            },
            routes,
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use merman_render_core::{
        Error,
        resources::{RenderResourcePolicy, ResourceLimitId},
        text::{TextMetrics, TextStyle},
    };
    use serde_json::json;

    use super::*;

    struct BoundaryProbe<'a> {
        work: &'a OperationWorkMeter,
        calls: RefCell<Vec<(String, usize)>>,
    }

    impl TextMeasurer for BoundaryProbe<'_> {
        fn measure(&self, _text: &str, _style: &TextStyle) -> TextMetrics {
            panic!("legacy C4 boundaries use calculateTextDimensions");
        }

        fn measure_mermaid_calculate_text_dimensions(
            &self,
            text: &str,
            style: &TextStyle,
        ) -> TextMetrics {
            assert_eq!(text, "Root");
            self.calls.borrow_mut().push((
                style.font_family.clone().expect("font family"),
                self.work.used(),
            ));
            TextMetrics {
                width: 91.0,
                height: 13.0,
                line_count: 1,
            }
        }
    }

    #[test]
    fn grid_preparation_preserves_probe_order_and_work_limit() {
        let model = serde_json::from_value(json!({
            "c4Type": "C4Context",
            "boundaries": [{"alias": "global", "label": "Root"}],
        }))
        .unwrap();
        let config = super::super::test_config(json!({"c4": {"boundaryFontFamily": "monospace"}}));
        let tree_work = 1 + "global".len();

        for limit in [17 + tree_work, 16 + tree_work] {
            let work = OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, limit)
                    .unwrap(),
            );
            let measurer = BoundaryProbe {
                work: &work,
                calls: RefCell::default(),
            };
            let prepared = C4Preparation {
                model: &model,
                config: &config,
                native_theme: None,
                measurer: &measurer,
                container: Size2D::new(640.0, 480.0),
                screen_available_width: Some(320.0),
                work_meter: &work,
            }
            .prepare_grid();
            assert_eq!(
                measurer.calls.into_inner(),
                [
                    ("sans-serif".to_owned(), 13 + tree_work),
                    ("monospace".to_owned(), 16 + tree_work)
                ]
            );
            assert_eq!(work.used(), limit);

            if limit == 17 + tree_work {
                let prepared = prepared.unwrap();
                let layout = prepared.layout();
                assert_eq!(layout.container_width, 640.0);
                assert_eq!(layout.container_height, 480.0);
                assert_eq!(layout.screen_available_width, Some(320.0));
                assert_eq!(layout.boundaries[0].label.width, 91.0);
                assert_eq!(layout.boundaries[0].label.height, 13.0);
            } else {
                assert!(matches!(
                    prepared,
                    Err(Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units"
                ));
            }
        }
    }

    #[cfg(feature = "layout-shoal")]
    #[test]
    fn canonical_preparation_passes_resolved_theme_and_keeps_routes_opaque() {
        use merman_render_core::text::DeterministicTextMeasurer;

        let model = serde_json::from_value(json!({
            "c4Type": "C4Context",
            "boundaries": [
                {"alias": "global"},
                {"alias": "region", "parentBoundary": "global"},
            ],
        }))
        .unwrap();
        let config = super::super::test_config(json!({
            "theme": "dark",
            "themeVariables": {"lineColor": "#123456", "textColor": "#abcdef"},
        }));
        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let measurer = DeterministicTextMeasurer::default();
        let preparation = || C4Preparation {
            model: &model,
            config: &config,
            native_theme: None,
            measurer: &measurer,
            container: Size2D::new(640.0, 480.0),
            screen_available_width: None,
            work_meter: &work,
        };

        let grid = preparation().prepare_grid().unwrap();
        assert_eq!(
            grid.cluster_theme.boundary_tokens(1),
            Some(("none", "#444444", "2.5"))
        );
        let unknown = merman_theme_contract::v2::Color::TRANSPARENT;
        assert_eq!(
            grid.text_paint.boundary_text_color(1, unknown),
            Some("#444444")
        );

        struct Routes(&'static str);

        let (prepared, routes) = preparation()
            .prepare_canonical(|raw_config, typography, cluster| {
                assert!(std::ptr::eq(raw_config, config.as_value()));
                assert!(typography.native_style().is_none());
                assert_eq!(cluster.boundary_tokens(1), Some(("none", "#123456", "2.5")));
                Ok((grid.layout, Routes("routed")))
            })
            .unwrap();
        assert_eq!(routes.0, "routed");
        assert_eq!(prepared.layout().boundaries[1].alias, "region");
        assert_eq!(
            prepared.text_paint.boundary_text_color(1, unknown),
            Some("#abcdef")
        );
    }
}
