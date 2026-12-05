//! State diagram (stateDiagram-v2) layout.
//!
//! Source semantics: Mermaid 12.0.0.

type StateDiagramModel = merman_model::families::state::StateDiagramRenderModel;
#[cfg(feature = "layout-shoal-flat")]
type StateNode = merman_model::families::state::StateDiagramRenderNode;

#[cfg(feature = "layout-shoal-flat")]
use merman_render_graph::state::StateCompatibilityPlan;
#[cfg(feature = "layout-shoal-flat")]
use merman_render_graph::state::StateLabelOwner;
pub(crate) use merman_render_graph::state::{StateLabelSidecar, StateStylePlan};
#[cfg(feature = "layout-shoal-flat")]
use merman_render_graph::state::{
    StateLabelSidecarBuilder, StateNodeStylePlan, state_value_to_label_text,
};

#[cfg(feature = "layout-shoal-flat")]
mod config {
    pub(super) use merman_render_graph::state::{StateConfigView, state_node_is_effective_group};
}

#[cfg(feature = "layout-shoal-flat")]
mod measure {
    pub(super) use merman_render_graph::state::{
        edge_label_metrics, state_fork_join_painted_dimensions, state_node_dimensions,
        title_label_metrics,
    };
}

#[cfg(feature = "layout-dagre")]
mod dagre_debug;
mod layout;
#[cfg(feature = "layout-shoal-flat")]
mod shoal;

#[cfg(feature = "layout-dagre")]
pub use dagre_debug::debug_build_state_diagram_dagre_graph;
pub(crate) use layout::{StateRoutes, prepare_state_diagram};
#[cfg(feature = "layout-dagre")]
pub use merman_render_graph::state::debug_extract_state_diagram_cluster_graph;
