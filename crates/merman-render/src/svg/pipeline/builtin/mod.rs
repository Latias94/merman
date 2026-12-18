pub mod attr_sanitize;
pub mod css_override;
pub mod css_sanitize;
pub mod foreign_object;
pub(crate) mod gitgraph_label;
pub(crate) mod id_rebase;
#[cfg(feature = "parity-svg")]
pub(crate) mod id_suffix;
#[cfg(feature = "parity-svg")]
pub(crate) mod quadrant_resvg_fallback;
pub mod root_background;
pub mod scoped_css;
#[cfg(feature = "parity-svg")]
pub(crate) mod timeline_marker;

pub use css_override::{CssOverridePolicy, CssOverridePostprocessor};
pub use css_sanitize::SanitizeCssPostprocessor;
pub use foreign_object::{ForeignObjectFallbackPostprocessor, StripForeignObjectPostprocessor};
pub(crate) use gitgraph_label::GitGraphBranchLabelBaselinePostprocessor;
pub(crate) use id_rebase::RebaseSvgIdsPostprocessor;
pub use root_background::RootBackgroundPostprocessor;
pub use scoped_css::ScopedCssPostprocessor;

pub use attr_sanitize::SanitizeSvgAttributesPostprocessor;
