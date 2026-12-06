use euclid::default::Size2D;
use merman_model::{families::c4::C4DiagramModel, presentation::PresentationConfig};
use merman_render_core::{Result, resources::OperationWorkMeter, text::TextMeasurer};
use merman_theme_contract::v2::FamilyTheme;
#[cfg(feature = "layout-shoal")]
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
    #[cfg(all(feature = "native-compact", feature = "layout-shoal"))]
    pub(super) uses_shoal: bool,
}

impl C4PreparedArtifact {
    pub const fn layout(&self) -> &C4DiagramLayout {
        &self.layout
    }

    #[cfg(all(test, feature = "native-compact"))]
    pub(super) fn layout_mut_for_test(&mut self) -> &mut C4DiagramLayout {
        &mut self.layout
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
        let (artifact, ()) = self.prepare(false, |typography_theme, cluster| {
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
        self.prepare(true, |typography, cluster| {
            let (layout, routes) = solve(self.config.as_value(), typography, cluster)?;
            self.validate_canonical_layout(&layout, typography)?;
            Ok((layout, routes))
        })
    }

    #[cfg(feature = "layout-shoal")]
    fn validate_canonical_layout(
        &self,
        layout: &C4DiagramLayout,
        typography: &C4TypographyThemePlan,
    ) -> Result<()> {
        let invalid = |message: String| merman_render_core::Error::InvalidModel { message };
        for (kind, expected, actual) in [
            (
                "boundary",
                self.model.boundaries.len(),
                layout.boundaries.len(),
            ),
            ("shape", self.model.shapes.len(), layout.shapes.len()),
            ("relationship", self.model.rels.len(), layout.rels.len()),
        ] {
            if expected != actual {
                return Err(invalid(format!(
                    "c4: canonical layout has {actual} {kind} records, expected {expected}"
                )));
            }
            self.work_meter.charge(expected)?;
        }
        let mismatch = |kind: &str, index: usize| {
            invalid(format!(
                "c4: canonical layout does not match {kind} record {index}"
            ))
        };
        let check = |kind: &str, index: usize, fields: &[(&str, &str)]| {
            let compared_bytes = fields
                .iter()
                .filter(|(source, placed)| source.len() == placed.len())
                .map(|(source, _)| source.len())
                .fold(0usize, usize::saturating_add);
            self.work_meter.charge(compared_bytes.div_ceil(32))?;
            for &(source, placed) in fields {
                if source != placed {
                    return Err(mismatch(kind, index));
                }
            }
            Ok(())
        };
        let wrap = super::C4ConfigView::new(self.config).layout_settings().wrap;
        for (index, (source, placed)) in self
            .model
            .boundaries
            .iter()
            .zip(&layout.boundaries)
            .enumerate()
        {
            let source_label = source.label.as_str();
            self.work_meter
                .charge(source_label.len().min(placed.label.text.len()).div_ceil(32))?;
            if source_label != placed.label.text {
                if !wrap || !source.wrap.unwrap_or(false) {
                    return Err(mismatch("boundary", index));
                }
                let expected = super::prepare_c4_legacy_text(
                    self.measurer,
                    source_label,
                    &typography.boundary_fonts().name.measurement_style,
                    true,
                    Some(placed.label.width),
                    self.work_meter,
                )?;
                self.work_meter.charge(
                    expected
                        .text
                        .len()
                        .min(placed.label.text.len())
                        .div_ceil(32),
                )?;
                if expected.text != placed.label.text {
                    return Err(mismatch("boundary", index));
                }
            }
            check(
                "boundary",
                index,
                &[
                    (&source.alias, &placed.alias),
                    (&source.parent_boundary, &placed.parent_boundary),
                ],
            )?;
        }
        for (index, (source, placed)) in self.model.shapes.iter().zip(&layout.shapes).enumerate() {
            check(
                "shape",
                index,
                &[
                    (&source.alias, &placed.alias),
                    (&source.parent_boundary, &placed.parent_boundary),
                    (source.type_c4_shape.as_str(), &placed.type_c4_shape),
                    (source.label.as_str(), &placed.label.text),
                ],
            )?;
        }
        for (index, (source, placed)) in self.model.rels.iter().zip(&layout.rels).enumerate() {
            check(
                "relationship",
                index,
                &[
                    (&source.from_alias, &placed.from),
                    (&source.to_alias, &placed.to),
                    (&source.rel_type, &placed.rel_type),
                ],
            )?;
        }
        Ok(())
    }

    fn prepare<Routes>(
        &self,
        uses_shoal: bool,
        solve: impl FnOnce(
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
        let (layout, routes) = solve(&typography_theme, &cluster_theme)?;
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
                #[cfg(all(feature = "native-compact", feature = "layout-shoal"))]
                uses_shoal,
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

    #[test]
    fn c4_grid_admits_shape_text_before_calling_the_measurer() {
        let text = "界".repeat(1024);
        let model = serde_json::from_value(json!({
            "c4Type": "C4Context",
            "boundaries": [{"alias": "global", "label": "Root"}],
            "shapes": [{
                "alias": "app",
                "parentBoundary": "global",
                "typeC4Shape": "system",
                "label": text,
                "techn": text,
                "descr": text,
            }],
        }))
        .unwrap();
        let config = super::super::test_config(json!({}));
        let tree_work = 2 + "global".len() * 2;
        let before_shape = tree_work + 17;
        let attempted = before_shape + "appglobalsystem".len() + 3 * text.len();
        let work = OperationWorkMeter::new(
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, attempted - 1)
                .unwrap(),
        );
        let measurer = BoundaryProbe {
            work: &work,
            calls: RefCell::default(),
        };
        let result = C4Preparation {
            model: &model,
            config: &config,
            native_theme: None,
            measurer: &measurer,
            container: Size2D::new(640.0, 480.0),
            screen_available_width: None,
            work_meter: &work,
        }
        .prepare_grid();
        assert!(matches!(
            result,
            Err(Error::ResourceLimitExceeded(error)) if error.actual == attempted
        ));
        assert_eq!(work.used(), before_shape);
    }

    #[test]
    fn c4_grid_admits_alias_bytes_before_endpoint_indexing_and_lookup() {
        let alias = "界".repeat(1024);
        let model = serde_json::from_value(json!({
            "c4Type": "C4Context",
            "boundaries": [{"alias": alias, "label": "Root"}],
            "rels": [{"from": alias, "to": alias, "type": "rel"}],
        }))
        .unwrap();
        let config = super::super::test_config(json!({}));
        let before_index = 1 + alias.len() + 17;
        let before_lookup = before_index + alias.len();
        for (previous, attempted) in [
            (before_index, before_lookup),
            (before_lookup, before_lookup + 2 * alias.len()),
        ] {
            let work = OperationWorkMeter::new(
                RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, attempted - 1)
                    .unwrap(),
            );
            let measurer = BoundaryProbe {
                work: &work,
                calls: RefCell::default(),
            };
            let result = C4Preparation {
                model: &model,
                config: &config,
                native_theme: None,
                measurer: &measurer,
                container: Size2D::new(640.0, 480.0),
                screen_available_width: None,
                work_meter: &work,
            }
            .prepare_grid();
            assert!(matches!(
                result,
                Err(Error::ResourceLimitExceeded(error)) if error.actual == attempted
            ));
            assert_eq!(work.used(), previous);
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
            grid.text_paint
                .boundary_title_paint(1, unknown, None)
                .map(|(ink, _)| ink),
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
            prepared
                .text_paint
                .boundary_title_paint(1, unknown, None)
                .map(|(ink, _)| ink),
            Some("#abcdef")
        );
    }

    #[cfg(feature = "layout-shoal")]
    #[test]
    fn c4_canonical_preparation_rejects_missing_or_misordered_layout_records() {
        use merman_render_core::text::DeterministicTextMeasurer;

        let model = serde_json::from_value(json!({
            "c4Type": "C4Context",
            "boundaries": [
                {"alias": "global"},
                {"alias": "region", "parentBoundary": "global", "label": "First region"},
                {"alias": "region", "parentBoundary": "global", "label": "Second region"},
            ],
            "shapes": [
                {"alias": "app", "parentBoundary": "global", "typeC4Shape": "system"},
                {"alias": "app", "parentBoundary": "region", "typeC4Shape": "system"},
            ],
            "rels": [{"from": "app", "to": "region", "type": "rel"}],
        }))
        .unwrap();
        let config = super::super::test_config(json!({}));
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

        let cases: [fn(&mut C4DiagramLayout); 6] = [
            |layout| layout.boundaries.truncate(1),
            |layout| layout.shapes.truncate(1),
            |layout| layout.boundaries.swap(0, 1),
            |layout| layout.boundaries.swap(1, 2),
            |layout| layout.shapes.swap(0, 1),
            |layout| layout.rels[0].to = "app".into(),
        ];
        for (index, change) in cases.into_iter().enumerate() {
            let mut layout = grid.layout().clone();
            change(&mut layout);
            let result = preparation().prepare_canonical(move |_, _, _| Ok((layout, ())));
            assert!(
                matches!(result, Err(Error::InvalidModel { .. })),
                "case {index}"
            );
        }
        assert!(
            preparation()
                .prepare_canonical(move |_, _, _| Ok((grid.layout, ())))
                .is_ok()
        );
    }

    #[cfg(feature = "layout-shoal")]
    #[test]
    fn c4_canonical_preparation_accepts_wrapping_but_rejects_swapped_boundary_titles() {
        use merman_render_core::text::DeterministicTextMeasurer;

        let model = serde_json::from_value(json!({
            "c4Type": "C4Context",
            "boundaries": [
                {"alias": "global"},
                {"alias": "region", "parentBoundary": "global", "label": "First region", "wrap": true},
                {"alias": "region", "parentBoundary": "global", "label": "Second region", "wrap": true},
            ],
        }))
        .unwrap();
        let config = super::super::test_config(json!({"c4": {"wrap": true}}));
        let work = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let measurer = DeterministicTextMeasurer::default();
        let preparation = || C4Preparation {
            model: &model,
            config: &config,
            native_theme: None,
            measurer: &measurer,
            container: Size2D::new(32.0, 480.0),
            screen_available_width: None,
            work_meter: &work,
        };
        let grid = preparation().prepare_grid().unwrap();
        for boundary in &grid.layout().boundaries[1..] {
            assert!(boundary.label.text.contains("<br/>"), "{boundary:?}");
        }
        let mut swapped = grid.layout().clone();
        swapped.boundaries.swap(1, 2);
        assert!(matches!(
            preparation().prepare_canonical(move |_, _, _| Ok((swapped, ()))),
            Err(Error::InvalidModel { .. })
        ));
        assert!(
            preparation()
                .prepare_canonical(move |_, _, _| Ok((grid.layout, ())))
                .is_ok()
        );
    }
}
