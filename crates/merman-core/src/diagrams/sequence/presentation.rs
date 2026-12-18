#[cfg(feature = "editor-facts")]
use crate::family::EditorFactsDemand;
use crate::{OperationControl, OperationControlResult, Result, SourcePresentationMetadata};

use super::model::SequenceDiagramModel;
use super::parse::{construct_sequence_semantic_source, sequence_wrap_enabled_from_config};

pub(crate) fn parse_sequence_model_for_render_controlled(
    code: &str,
    meta: &SourcePresentationMetadata,
    control: &OperationControl,
) -> OperationControlResult<Result<SequenceDiagramModel>> {
    let reject_yaml_anchors = crate::config::compatibility::reject_yaml_anchors(
        meta.effective_config.compatibility_policy(),
        meta.effective_config.as_config(),
        control,
    );
    let construction = construct_sequence_semantic_source(
        code,
        sequence_wrap_enabled_from_config(meta.effective_config.as_config()),
        reject_yaml_anchors,
        #[cfg(feature = "editor-facts")]
        EditorFactsDemand::Omit,
        control,
    )?;
    match construction {
        Ok(source) => Ok(Ok(source.model)),
        Err(failure) => Ok(Err(failure.into_parse_error_for_type(&meta.diagram_type))),
    }
}
