//! Layout and SVG emission for Merman's structured diagram families.

#![forbid(unsafe_code)]

#[cfg(feature = "diagram-block")]
#[doc(hidden)]
pub mod block;

#[cfg(feature = "diagram-cynefin")]
#[doc(hidden)]
pub mod cynefin;

#[cfg(all(
    feature = "native-compact",
    any(
        feature = "diagram-gantt",
        feature = "diagram-journey",
        feature = "diagram-timeline"
    )
))]
mod compact;

#[cfg(feature = "diagram-event-modeling")]
#[doc(hidden)]
pub mod eventmodeling;

#[cfg(feature = "diagram-gantt")]
#[doc(hidden)]
pub mod gantt;

#[cfg(feature = "diagram-info")]
#[doc(hidden)]
pub mod info;
#[cfg(feature = "diagram-ishikawa")]
#[doc(hidden)]
pub mod ishikawa;
#[cfg(feature = "diagram-journey")]
#[doc(hidden)]
pub mod journey;
#[cfg(all(feature = "diagram-journey", feature = "native-compact"))]
#[doc(hidden)]
pub use journey::with_journey_compact_scene;
#[cfg(feature = "diagram-json")]
#[doc(hidden)]
pub mod json;
#[cfg(feature = "diagram-kanban")]
#[doc(hidden)]
pub mod kanban;
#[cfg(feature = "diagram-packet")]
#[doc(hidden)]
pub mod packet;
#[cfg(feature = "diagram-railroad")]
#[doc(hidden)]
pub mod railroad;

#[cfg(feature = "diagram-timeline")]
#[doc(hidden)]
pub mod timeline;

#[cfg(feature = "diagram-tree-view")]
#[doc(hidden)]
pub mod tree_view;
