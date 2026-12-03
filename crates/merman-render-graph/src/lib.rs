//! Rendering primitives for Mermaid graph diagram families.

#![forbid(unsafe_code)]

#[cfg(feature = "diagram-architecture")]
#[doc(hidden)]
pub mod architecture;

#[cfg(feature = "diagram-c4")]
#[doc(hidden)]
pub mod c4;

#[cfg(feature = "diagram-class")]
#[doc(hidden)]
pub mod class;

#[cfg(all(
    feature = "layout-dagre",
    any(feature = "diagram-class", feature = "diagram-state")
))]
#[doc(hidden)]
pub mod dagre_debug;

#[cfg(feature = "diagram-er")]
#[doc(hidden)]
pub mod er;

#[cfg(feature = "diagram-git-graph")]
#[doc(hidden)]
pub mod gitgraph;

#[cfg(all(
    feature = "layout-grid",
    any(feature = "diagram-er", feature = "diagram-requirement")
))]
mod grid_edges;

#[cfg(any(
    feature = "diagram-er",
    all(
        feature = "layout-grid",
        any(
            feature = "diagram-requirement",
            feature = "diagram-state",
            feature = "diagram-usecase"
        )
    )
))]
mod label_rect;

#[cfg(feature = "diagram-mindmap")]
#[doc(hidden)]
pub mod mindmap;

#[cfg(feature = "diagram-requirement")]
#[doc(hidden)]
pub mod requirement;

#[cfg(feature = "diagram-state")]
#[doc(hidden)]
pub mod state;

#[cfg(all(
    test,
    any(
        feature = "diagram-class",
        feature = "diagram-requirement",
        feature = "diagram-usecase"
    )
))]
mod test_support;

#[cfg(feature = "diagram-usecase")]
#[doc(hidden)]
pub mod usecase;
