//! Layout preparation, geometry, and SVG drawing for Sequence and ZenUML diagrams.

#![forbid(unsafe_code)]

#[cfg(any(feature = "diagram-sequence", feature = "lean-sequence"))]
#[doc(hidden)]
pub mod activation;

#[cfg(any(feature = "diagram-sequence", feature = "lean-sequence"))]
#[doc(hidden)]
pub mod actor;

#[cfg(any(feature = "diagram-sequence", feature = "lean-sequence"))]
#[doc(hidden)]
pub mod frame;

#[cfg(any(feature = "diagram-sequence", feature = "lean-sequence"))]
#[doc(hidden)]
pub mod model;

#[cfg(any(feature = "diagram-sequence", feature = "lean-sequence"))]
#[doc(hidden)]
pub mod preparation;

#[cfg(any(feature = "diagram-sequence", feature = "lean-sequence"))]
#[doc(hidden)]
pub mod rect_paint;

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
#[doc(hidden)]
pub mod svg;

#[cfg(all(
    feature = "lean-sequence",
    not(all(feature = "diagram-sequence", feature = "svg"))
))]
mod svg;

#[cfg(feature = "lean-sequence")]
#[doc(hidden)]
pub mod lean;

#[cfg(feature = "diagram-zenuml")]
#[doc(hidden)]
pub mod zenuml;
