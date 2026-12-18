//! Sequence and ZenUML layouts for Merman's ASCII renderer.

#![forbid(unsafe_code)]

#[allow(
    unused_imports,
    reason = "Family features select different shared primitives"
)]
use merman_ascii_core::{
    AsciiCharset, AsciiColorRole, AsciiError, AsciiRenderOptions, AsciiViewportPolicy, Result,
    canvas, color, error, operation, options, resource, safe_text, style_color, text,
};

#[cfg(feature = "diagram-sequence")]
#[doc(hidden)]
pub mod sequence;
#[cfg(feature = "diagram-zenuml")]
mod zenuml;

#[cfg(feature = "diagram-zenuml")]
#[doc(hidden)]
pub use zenuml::render_zenuml_overview;

#[cfg(feature = "diagram-sequence")]
use merman_model::families::sequence::SequenceDiagramModel;
#[cfg(feature = "diagram-sequence")]
use options::SequenceLayoutPolicy;

#[cfg(feature = "diagram-sequence")]
#[doc(hidden)]
pub fn render_sequence_model(
    model: &SequenceDiagramModel,
    options: &AsciiRenderOptions,
    layout: SequenceLayoutPolicy,
    execution: &operation::AsciiExecution<'_>,
) -> Result<String> {
    execution.checkpoint(merman_model::OperationPhase::Semantic)?;
    let mut resources = execution.new_resource_context(merman_model::OperationPhase::Semantic);
    let diagram = sequence::from_sequence_model(model, layout, &mut resources, *execution)?;
    sequence::render_sequence_diagram_with_resolved_policy(
        &diagram,
        model.title.as_deref().filter(|title| !title.is_empty()),
        options,
        layout,
        &mut resources,
        *execution,
    )
}
