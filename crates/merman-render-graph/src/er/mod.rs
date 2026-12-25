//! ER configuration, prepared labels and styles, layout adapters, and complete SVG emission.

mod binding;
mod config;
#[cfg(feature = "layout-dagre")]
mod dagre;
#[cfg(feature = "layout-elk")]
mod elk;
mod endpoints;
mod geometry;
#[cfg(feature = "layout-grid")]
mod grid;
mod labels;
#[cfg(feature = "layout-layered")]
mod layered;
mod layout;
mod markers;
mod native_theme;
mod preparation;
mod source_style;
mod stylesheet;
mod svg;
mod swimlane;
mod swimlane_layout;
mod theme;
mod typography_admission;

pub use binding::ErCssBinding;
pub use config::{ErConfigView, ErEntityMeasurementSettings, ErLayoutSettings, ErRenderSettings};
#[cfg(feature = "layout-dagre")]
pub use dagre::{ErDagreLayout, layout as layout_dagre};
#[cfg(feature = "layout-elk")]
pub use elk::{ErElkLayout, layout as layout_elk};
#[doc(hidden)]
pub use endpoints::ErEndpointAliases;
#[cfg(any(feature = "layout-dagre", feature = "layout-elk"))]
use geometry::calc_label_position;
pub use geometry::{
    ErRoutePlan, ErSvgGeometry, ErSvgLayoutView, ErSvgRouteKind, er_layout_bounds,
    er_rel_idx_from_edge_id,
};
#[cfg(feature = "layout-grid")]
pub use grid::{ErGridLayout, layout as layout_grid};
pub use labels::{
    ErBoxLabel, ErPreparedLabels, ErPreparedRelationshipLabel, er_subgraph_title_metrics,
    er_swimlane_title_metrics,
};
#[cfg(feature = "layout-layered")]
pub use layered::{
    ErLayeredError, ErLayeredLabels, ErLayeredLayout, ErLayeredPaint, layout as layout_layered,
};
pub use layout::ErDiagramLayout;
pub use markers::{ErMarkerDefs, er_marker_id, er_unified_marker_id, write_er_marker_definitions};
#[cfg(feature = "layout-shoal")]
pub use markers::{er_canonical_marker, er_marker_paint_bounds};
pub use native_theme::ErNativeStyle;
pub use preparation::ErPreparation;
pub use source_style::{
    ErEntitySourceStyle, ErRowVisual, ErSourceVisual, ErSubgraphSourceStyles,
    compile_er_entity_source_style, prepare_er_source_visuals, prepare_er_subgraph_source_styles,
};
pub use stylesheet::{
    er_color_indices, er_css_with_resolved_typography, er_redux_color_id, write_er_stylesheet,
};
#[cfg(feature = "native-compact")]
pub use svg::compact::{ErCompactRequest, with_native_compact_scene};
#[doc(hidden)]
pub use svg::render_er_diagram_svg_model_with_title_cutouts;
#[cfg(feature = "layout-shoal")]
#[doc(hidden)]
pub use svg::render_er_diagram_svg_model_with_title_overlays;
#[cfg(feature = "layout-shoal")]
pub use svg::{ErCanonicalEdge, ErCanonicalEdgePainter};
pub use svg::{ErPreparedSvgLayout, ErSvgContext, ErSvgRoute, render_er_diagram_svg_model};
pub use swimlane::ErSwimlanePaintLayout;
pub use theme::ErEntityThemePlan;
pub use typography_admission::unsupported_html_style;
#[doc(hidden)]
pub use typography_admission::unsupported_html_style_with_topology;
