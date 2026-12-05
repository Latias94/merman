//! Source parsing for Mermaid Flowchart, Swimlane, and Agentflow.

#![forbid(unsafe_code)]

#[cfg(feature = "diagram-agentflow")]
#[doc(hidden)]
pub mod agentflow;

#[cfg(any(
    feature = "lean-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
pub mod flowchart;

#[cfg(any(
    feature = "lean-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
#[doc(hidden)]
pub mod grid;

#[cfg(all(
    feature = "source-config",
    any(
        feature = "lean-flowchart",
        feature = "diagram-swimlane",
        feature = "diagram-agentflow"
    )
))]
mod metadata;
