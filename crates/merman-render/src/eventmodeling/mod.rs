//! Event Modeling layout types remain available through [`crate::model`].

#[cfg(feature = "layout-shoal-flat")]
mod shoal;

pub(crate) use merman_render_structured::eventmodeling::{
    EventModelingPrepared, EventModelingSvgContext, prepare_eventmodeling_diagram,
    render_eventmodeling_diagram_svg,
};
#[cfg(feature = "layout-shoal-flat")]
pub(crate) use shoal::route_eventmodeling_relations;
