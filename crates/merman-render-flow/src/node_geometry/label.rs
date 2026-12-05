use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    config::{ConfigLookup, config_f64},
    text::{WrapMode, literal_label::FlowchartSvgWidthMode},
};

use crate::shapes::{FlowchartShape, is_flowchart_process_shape};

#[derive(Clone, Copy)]
pub(crate) enum LabelMinimum {
    Mermaid,
    Canonical {
        natural_decision: bool,
        natural_triangles: bool,
    },
}

impl LabelMinimum {
    pub(crate) fn shoal_swimlane(config: &PresentationConfig, natural_decision: bool) -> Self {
        Self::shoal_flowchart(config, natural_decision, false)
    }

    pub(crate) fn shoal_flowchart(
        config: &PresentationConfig,
        native: bool,
        agentflow: bool,
    ) -> Self {
        let explicit = owns_min_node_width(config, agentflow);
        Self::Canonical {
            natural_decision: native && !explicit,
            natural_triangles: !explicit,
        }
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub(crate) fn with_native_decision(self, native: bool) -> Self {
        match self {
            Self::Canonical {
                natural_decision,
                natural_triangles,
            } => Self::Canonical {
                natural_decision: native && natural_decision,
                natural_triangles,
            },
            Self::Mermaid => self,
        }
    }

    #[cfg(any(
        test,
        feature = "layout-elk",
        feature = "layout-grid",
        feature = "layout-layered",
        feature = "layout-shoal-flat",
        all(
            feature = "layout-swimlane",
            any(feature = "diagram-flowchart", feature = "diagram-swimlane")
        )
    ))]
    pub(crate) fn dimension_floor(
        config: &PresentationConfig,
        configured: f64,
        native_svg_process: bool,
        agentflow: bool,
    ) -> f64 {
        if native_svg_process && !owns_min_node_width(config, agentflow) {
            24.0
        } else {
            configured
        }
    }
}

fn owns_min_node_width(config: &PresentationConfig, agentflow: bool) -> bool {
    let path = if agentflow
        && config
            .get("agentflow")
            .and_then(|section| section.get("minNodeWidth"))
            .is_some()
    {
        "agentflow.minNodeWidth"
    } else {
        "flowchart.minNodeWidth"
    };
    config.explicit_config_owns_path(path)
        && config_f64(config, &["flowchart", "minNodeWidth"]).is_some()
}

pub(crate) fn configured_min_node_width(config: &(impl ConfigLookup + ?Sized)) -> f64 {
    config_f64(config, &["flowchart", "minNodeWidth"])
        .unwrap_or(0.0)
        .max(0.0)
}

/// The FlowDB minimum only reaches ordinary nodes that use `labelHelper`.
/// Asset shapes set `node.width` before calling it; fixed-size symbols and label-derived
/// circles opt out of it.
pub fn flowchart_node_label_min_width(
    raw_label: &str,
    layout_shape: Option<&str>,
    config: &PresentationConfig,
) -> f64 {
    flowchart_node_label_min_width_with_value(
        raw_label,
        layout_shape,
        configured_min_node_width(config),
    )
}

pub(crate) fn flowchart_node_label_min_width_with_value(
    raw_label: &str,
    layout_shape: Option<&str>,
    min_node_width: f64,
) -> f64 {
    label_min_width_with_value(
        raw_label,
        layout_shape,
        min_node_width,
        LabelMinimum::Mermaid,
    )
}

pub(crate) fn label_min_width_with_value(
    raw_label: &str,
    layout_shape: Option<&str>,
    min_node_width: f64,
    minimum: LabelMinimum,
) -> f64 {
    if min_node_width.to_bits() == 0 || raw_label.is_empty() {
        return 0.0;
    }
    let shape = FlowchartShape::resolve(layout_shape.unwrap_or("squareRect"));
    let natural_outline = match minimum {
        LabelMinimum::Mermaid => false,
        LabelMinimum::Canonical {
            natural_decision,
            natural_triangles,
        } => {
            (natural_triangles
                && matches!(
                    shape,
                    Some(FlowchartShape::Triangle | FlowchartShape::ManualFile)
                ))
                || (natural_decision && shape == Some(FlowchartShape::Diamond))
        }
    };
    if natural_outline
        || matches!(
            shape,
            Some(
                FlowchartShape::Anchor
                    | FlowchartShape::Circle
                    | FlowchartShape::Choice
                    | FlowchartShape::CrossedCircle
                    | FlowchartShape::DoubleCircle
                    | FlowchartShape::FilledCircle
                    | FlowchartShape::ForkJoin
                    | FlowchartShape::FramedCircle
                    | FlowchartShape::SmallCircle
                    | FlowchartShape::LightningBolt
                    | FlowchartShape::Icon
                    | FlowchartShape::IconCircle
                    | FlowchartShape::IconRounded
                    | FlowchartShape::IconSquare
                    | FlowchartShape::ImageSquare
                    | FlowchartShape::CollapsedGroup
            )
        )
    {
        return 0.0;
    }
    min_node_width
}

pub fn flowchart_node_svg_width_mode(
    raw_label: &str,
    label_type: &str,
    wrap_mode: WrapMode,
    layout_shape: &str,
) -> FlowchartSvgWidthMode {
    if wrap_mode == WrapMode::SvgLike
        && label_type != "markdown"
        && !raw_label.contains('<')
        && !raw_label.contains('>')
        && is_flowchart_process_shape(layout_shape)
    {
        FlowchartSvgWidthMode::ComputedLength
    } else {
        FlowchartSvgWidthMode::Bbox
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::resources::InputResourcePolicy;
    use merman_model::{MermaidConfig, OperationControl};

    #[test]
    fn native_canonical_floor_preserves_explicit_min_node_width() {
        let config = PresentationConfig::empty_object();
        assert_eq!(
            LabelMinimum::dimension_floor(&config, 120.0, true, false),
            24.0
        );
        assert_eq!(
            LabelMinimum::dimension_floor(&config, 120.0, false, false),
            120.0
        );
        assert_eq!(
            label_min_width_with_value(
                "Ready?",
                Some("diamond"),
                120.0,
                LabelMinimum::shoal_flowchart(&config, true, false),
            ),
            0.0
        );

        for width in [0.0, 120.0, 144.0] {
            let config = PresentationConfig::from_config_controlled(
                MermaidConfig::from_value(
                    serde_json::json!({"flowchart": {"minNodeWidth": width}}),
                ),
                &InputResourcePolicy::default(),
                &OperationControl::new(),
            )
            .unwrap()
            .unwrap();
            let floor = LabelMinimum::dimension_floor(
                &config,
                configured_min_node_width(&config),
                true,
                false,
            );
            assert_eq!(floor, width);
            for (shape, agentflow, expected) in [
                ("diamond", false, width),
                ("diamond", true, width),
                ("tri", false, width),
                ("manual-file", false, width),
                ("squareRect", false, width),
            ] {
                assert_eq!(
                    label_min_width_with_value(
                        "Q",
                        Some(shape),
                        floor,
                        LabelMinimum::shoal_flowchart(&config, true, agentflow),
                    ),
                    expected,
                );
            }
        }
    }
}
