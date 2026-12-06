//! Pie layout, presentation bindings, and SVG emission.

#[cfg(feature = "native-compact")]
mod compact;
mod config;
mod geometry;
mod layout;
mod model;
mod native_theme;
mod preparation;
mod svg;
mod theme;

#[cfg(feature = "native-compact")]
pub use compact::{with_pie_compact_scene, with_pie_compact_scene_with_native_context};
pub use config::{PieConfigView, PieLegendPosition, PieRenderSettings};
pub use geometry::{native_pie_slice_path, pie_group_offset, pie_slice_class, pie_slice_path};
pub use layout::{layout_mermaid_pie, native_legend_baseline_y, pie_legend_text};
pub use model::{PieDiagramLayout, PieLegendItemLayout, PieSliceLayout};
pub use native_theme::PieNativeStyle;
pub use preparation::{PieAppearance, prepare_pie_diagram};
pub use svg::{
    PieNativeSvgContext, PieSvgContext, render_pie_svg, write_mermaid_css_rules,
    write_mermaid_svg_body, write_native_svg_body, write_svg_accessibility,
};
pub use theme::{PieMermaidCss, PieMermaidStyle, PieTextRole, PieThemePlan};

pub const PIE_LEGEND_RECT_SIZE_PX: f64 = 18.0;
pub const PIE_LEGEND_SPACING_PX: f64 = 4.0;
pub const PIE_TITLE_BASELINE_Y_PX: f64 = -200.0;
pub const PIE_TITLE_CLASS: &str = "pieTitleText";

const PIE_MARGIN_PX: f64 = 40.0;
