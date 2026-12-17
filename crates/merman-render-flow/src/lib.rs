//! Layout configuration, shape vocabulary, and geometry for flow diagrams.

#![forbid(unsafe_code)]

#[doc(hidden)]
pub mod bpmn;

#[cfg(any(
    feature = "lean-flowchart",
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
mod classic_geometry;

#[cfg(any(
    all(feature = "lean-flowchart", feature = "layout-shoal-flat"),
    all(
        feature = "native-compact",
        any(feature = "diagram-agentflow", feature = "diagram-flowchart"),
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal-flat"
        )
    )
))]
mod compact_style;

#[cfg(any(
    feature = "lean-flowchart",
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[path = "node_body/cylinders.rs"]
mod cylinders;

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod class_style;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod cluster_shell;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod document;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod edge_geometry;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod edge_labels;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod edge_svg;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod graph;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod hierarchy;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod source_style;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod style;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod stylesheet;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod svg;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod svg_label;

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod typography;

#[cfg(feature = "layout-dagre")]
#[doc(hidden)]
pub mod dagre;
#[cfg(all(
    feature = "layout-elk",
    any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    )
))]
#[doc(hidden)]
pub mod elk;
#[cfg(all(
    feature = "layout-grid",
    any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    )
))]
#[doc(hidden)]
pub mod grid;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod lane_title;
#[cfg(all(
    feature = "layout-layered",
    any(
        feature = "diagram-flowchart",
        feature = "diagram-agentflow",
        feature = "diagram-swimlane"
    )
))]
#[doc(hidden)]
pub mod layered;
#[cfg(any(
    feature = "lean-flowchart",
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod layout_config;
#[cfg(all(
    any(
        feature = "layout-elk",
        feature = "layout-grid",
        feature = "layout-layered",
        feature = "layout-shoal-flat"
    ),
    any(
        feature = "diagram-agentflow",
        feature = "diagram-flowchart",
        feature = "diagram-swimlane"
    )
))]
#[doc(hidden)]
pub mod measured;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod preparation;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod projection;
#[cfg(any(
    feature = "lean-flowchart",
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod shapes;

#[cfg(any(
    feature = "lean-flowchart",
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
pub mod shape_geometry;
#[cfg(feature = "layout-swimlane")]
#[doc(hidden)]
pub mod swimlane;

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod markers;

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod node_body;

#[cfg(any(
    feature = "lean-flowchart",
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod node_geometry;

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod node_inventory;

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-flowchart",
    feature = "diagram-swimlane"
))]
#[doc(hidden)]
pub mod theme;

#[cfg(all(feature = "lean-flowchart", feature = "layout-shoal-flat"))]
#[doc(hidden)]
pub mod lean;

#[cfg(all(
    not(feature = "rough-svg"),
    any(
        feature = "diagram-flowchart",
        feature = "diagram-agentflow",
        feature = "diagram-swimlane",
        all(feature = "lean-flowchart", feature = "layout-shoal-flat")
    )
))]
fn check_rough_config(
    config: &merman_model::presentation::PresentationConfig,
    diagram_type: &str,
    rough: bool,
) -> merman_render_core::Result<()> {
    if rough
        || matches!(
            config.get_str("look").map(str::trim),
            Some("handDrawn" | "sketch")
        )
        || config.get_str("theme").map(str::trim) == Some("sketch")
    {
        return Err(merman_render_core::Error::MissingCapability {
            capability: merman_render_core::RenderCapability::RoughSvg,
            diagram_type: diagram_type.to_owned(),
        });
    }
    Ok(())
}
