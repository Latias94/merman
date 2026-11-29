//! State provider selection and the host-owned Shoal bridge.

use super::{StateDiagramModel, StateLabelSidecar, StateStylePlan};
use crate::Result;
#[cfg(feature = "layout-shoal")]
use crate::graph_layout::canonical::CanonicalRoutes;
use crate::layout_backend::rootless_layout_providers;
use crate::model::StateDiagramLayout;
use merman_model::presentation::PresentationConfig;
#[cfg(feature = "layout-shoal")]
use merman_render_core::layout_backend::GraphLayoutBackend;
use merman_render_graph::state;
#[cfg(feature = "layout-shoal")]
pub(super) use merman_render_graph::state::{
    note_group_owner_id, state_hidden_prefixes, validate_state_parent_cycles,
};

type PreparedState = (
    StateDiagramLayout,
    StateRoutes,
    StateLabelSidecar,
    StateStylePlan,
);

#[derive(Debug)]
pub(crate) enum StateRoutes {
    Prepared(state::StateRoutePlan),
    #[cfg(feature = "layout-shoal")]
    Canonical(Box<CanonicalRoutes>),
}

#[cfg(feature = "layout-shoal")]
impl StateRoutes {
    pub(crate) fn placement(&self) -> Option<&crate::layout_frame::GraphPlacement> {
        match self {
            Self::Prepared(_) => None,
            Self::Canonical(routes) => Some(&routes.placement),
        }
    }
}

pub(crate) fn prepare_state_diagram(
    model: &StateDiagramModel,
    config: &PresentationConfig,
    execution: &crate::LayoutExecution<'_>,
) -> Result<PreparedState> {
    let backend = execution.layout_backend();
    let session = execution.family.session();
    let preparation = state::StatePreparation {
        model,
        config,
        native_theme: execution.native_family_theme(),
        canvas_background: session.canvas_background(),
        measurer: execution.text_measurer(),
        work_meter: session.work_meter(),
    };
    #[cfg(feature = "layout-shoal")]
    if backend == GraphLayoutBackend::Shoal {
        return preparation.prepare_canonical(|style, labels, work| {
            super::shoal::layout_state_diagram_shoal(
                model,
                config.as_value(),
                style,
                Some(labels),
                execution,
                work,
            )
            .map(|(layout, routes)| (layout, StateRoutes::Canonical(Box::new(routes))))
        });
    }

    preparation
        .prepare_noncanonical(backend, rootless_layout_providers(Some(session)))
        .map(|(layout, plan, labels, style)| (layout, StateRoutes::Prepared(plan), labels, style))
}
