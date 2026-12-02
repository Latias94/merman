use merman_model::presentation::PresentationConfig;
use merman_render_core::{
    config::{ConfigLookup, config_f64},
    text::{WrapMode, literal_label::FlowchartSvgWidthMode},
};

use crate::shapes::{FlowchartShape, is_flowchart_process_shape};

#[derive(Clone, Copy)]
pub(crate) enum LabelMinimum {
    Mermaid,
    Canonical { natural_decision: bool },
}

impl LabelMinimum {
    pub(crate) fn canonical(natural_decision: bool) -> Self {
        Self::Canonical { natural_decision }
    }

    pub(crate) fn shoal_flowchart(
        config: &PresentationConfig,
        native: bool,
        agentflow: bool,
    ) -> Self {
        // Agentflow keeps its semantic decision sizing. Flowchart's natural decision is
        // a theme default that yields to an authored label minimum, including zero.
        Self::canonical(
            native && (agentflow || !config.explicit_config_owns_path("flowchart.minNodeWidth")),
        )
    }

    pub(crate) fn dimension_floor(
        config: &PresentationConfig,
        configured: f64,
        native_svg_process: bool,
    ) -> f64 {
        if native_svg_process && !config.explicit_config_owns_path("flowchart.minNodeWidth") {
            24.0
        } else {
            configured
        }
    }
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
    let shape = FlowchartShape::resolve(layout_shape.unwrap_or("squareRect"));
    let natural_outline = match minimum {
        LabelMinimum::Mermaid => false,
        LabelMinimum::Canonical { natural_decision } => {
            matches!(
                shape,
                Some(FlowchartShape::Triangle | FlowchartShape::ManualFile)
            ) || (natural_decision && shape == Some(FlowchartShape::Diamond))
        }
    };
    if raw_label.is_empty()
        || natural_outline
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
        assert_eq!(LabelMinimum::dimension_floor(&config, 120.0, true), 24.0);
        assert_eq!(LabelMinimum::dimension_floor(&config, 120.0, false), 120.0);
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
            let floor =
                LabelMinimum::dimension_floor(&config, configured_min_node_width(&config), true);
            assert_eq!(floor, width);
            for (shape, agentflow, expected) in [
                ("diamond", false, width),
                ("diamond", true, 0.0),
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
