use std::sync::Arc;

use merman_model::{families::sequence::SequenceDiagramModel, presentation::PresentationConfig};
use merman_render_core::{
    resources::OperationWorkMeter, root_svg::RootViewportContext, svg_css::SvgId,
    text::TextMeasurer,
};
use merman_theme_contract::v2::Color;

use crate::preparation::SequencePreparedArtifact;

mod actor_effect;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
mod actor_man;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
mod actor_man_glyphs;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
mod actor_popup;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
mod actor_shapes;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
mod actors;
mod arrowhead;
mod block_text;
mod blocks;
#[cfg(any(feature = "native-compact", feature = "lean-sequence"))]
pub(crate) mod compact;
mod control_paint;
mod css;
mod frames;
mod geometry;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
mod interactions;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
mod math_label;
mod messages;
mod model;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
mod notes;
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
mod render;
mod root;
mod settings;

#[cfg(all(feature = "diagram-sequence", feature = "native-compact"))]
pub use compact::{
    SequenceCompactError, SequenceCompactPolicy, render_compact, with_compact_scene,
};
#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
pub use render::render_parity;

use crate::preparation::SequenceOperationCheckpoints as SequenceEmitCheckpoints;

/// Borrowed inputs for one emission of a paired Sequence artifact.
///
/// The viewport and diagram ID describe the same validated scope. The measurer and meter come
/// from the operation that owns the prepared artifact.
pub struct SequenceSvgRequest<'a> {
    pub prepared: &'a SequencePreparedArtifact,
    pub semantic: &'a SequenceDiagramModel,
    pub config: &'a PresentationConfig,
    pub measurer: &'a dyn TextMeasurer,
    pub diagram_id: SvgId<'a>,
    pub viewport: RootViewportContext<'a>,
    pub work_meter: &'a Arc<OperationWorkMeter>,
    pub canvas_background: Option<Color>,
}

mod prelude {
    pub(super) use merman_render_core::{
        Bounds, Error, LayoutNode, Result, root_svg,
        text::{TextMeasurer, TextStyle},
    };
    #[cfg(all(feature = "diagram-sequence", feature = "svg"))]
    pub(super) use merman_render_core::{
        number_format::canonical_number as fmt,
        svg_css::{SvgId as SvgDiagramId, scoped_drop_shadow, scoped_svg_url},
        svg_output::{BoundedSvgOutput, SvgOutput},
        xml::{escape_attr, escape_attr_display, escape_xml, escape_xml_display},
    };
    #[cfg(all(feature = "diagram-sequence", feature = "svg"))]
    pub(super) use std::fmt::Write;

    pub(super) use crate::model::SequenceDiagramLayout;
}

#[cfg(all(feature = "diagram-sequence", feature = "svg"))]
/// Escape a prepared text node without interpreting another entity layer.
fn escape_prepared_text(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    merman_render_core::xml::escape_xml_raw_into(&mut escaped, text);
    escaped
}

#[cfg(all(test, feature = "diagram-sequence", feature = "svg"))]
fn presentation_config(value: serde_json::Value) -> PresentationConfig {
    use merman_model::{
        MermaidConfig, OperationControl,
        resources::{InputResourcePolicy, ResourceProfile},
    };

    PresentationConfig::from_config_controlled(
        MermaidConfig::from_value(value),
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}
