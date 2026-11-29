pub use merman_render_core::swimlane::config::{
    DEFAULT_LANE_ID, DEFAULT_LANE_PADDING, SwimlaneConfig,
};

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
pub const GROUP_PADDING: f64 = 8.0;
