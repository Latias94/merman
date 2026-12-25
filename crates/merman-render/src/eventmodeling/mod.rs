//! Event Modeling layout types remain available through [`crate::model`].

#[cfg(feature = "layout-shoal-flat")]
mod shoal;

pub(crate) use merman_render_structured::eventmodeling::{
    EventModelingLayoutOptions, EventModelingPrepared, prepare_eventmodeling_diagram_with_options,
};
#[cfg(feature = "parity-svg")]
pub(crate) use merman_render_structured::eventmodeling::{
    EventModelingSvgContext, render_eventmodeling_diagram_svg,
};
#[cfg(feature = "layout-shoal-flat")]
pub(crate) use shoal::route_eventmodeling_relations;
