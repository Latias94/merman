//! Core entry points for the single logical `json` diagram family (`json`, `yaml`).

#[cfg(feature = "editor-facts")]
use crate::EditorSemanticFacts;
#[cfg(feature = "editor-facts")]
use crate::family::EditorFactsDemand;
use crate::family::SemanticConstruction;
use crate::{CompatibilityPolicy, Error, MermaidConfig, OperationControl, OperationControlResult};
#[cfg(feature = "lean-presentation")]
use crate::{Result, SourcePresentationMetadata};
use merman_core_structured::json::{JsonParseOptions, parse_json_diagram_controlled};
pub(crate) use merman_model::families::json::JsonDiagramModel;

pub(crate) fn sanitize_common_db_fields(model: &mut JsonDiagramModel, config: &MermaidConfig) {
    crate::common_db::sanitize_optional_title(&mut model.title, config);
    crate::common_db::sanitize_optional_acc_title(&mut model.acc_title, config);
    crate::common_db::sanitize_optional_acc_descr(&mut model.acc_descr, config);
}

#[cfg(feature = "editor-facts")]
fn empty_editor_facts(demand: EditorFactsDemand) -> Option<EditorSemanticFacts> {
    if matches!(demand, EditorFactsDemand::Omit) {
        None
    } else {
        Some(EditorSemanticFacts::new())
    }
}

fn construct_json_model_controlled(
    code: &str,
    diagram_type: &str,
    config: &MermaidConfig,
    title: Option<&str>,
    policy: CompatibilityPolicy,
    #[cfg(feature = "editor-facts")] editor_demand: EditorFactsDemand,
    control: &OperationControl,
) -> OperationControlResult<SemanticConstruction<JsonDiagramModel>> {
    let options = JsonParseOptions {
        reject_yaml_anchors: crate::config::compatibility::reject_yaml_anchors(
            policy, config, control,
        ),
    };
    let parsed = parse_json_diagram_controlled(code, options, control)?;
    #[cfg(feature = "editor-facts")]
    let mut editor_facts = empty_editor_facts(editor_demand);
    match parsed {
        Ok(mut model) => {
            if model.title.is_none() {
                model.title = title.map(str::to_owned);
            }
            Ok(SemanticConstruction {
                model: Ok(model),
                #[cfg(feature = "editor-facts")]
                editor_facts,
            })
        }
        Err(issue) => {
            #[cfg(feature = "editor-facts")]
            if let Some(facts) = editor_facts.as_mut() {
                facts.mark_recovered_from_parse_error(issue.message.clone(), issue.span);
            }
            let err = if let Some(span) = issue.span {
                Error::diagram_parse_exact(diagram_type, issue.message, span)
            } else {
                Error::diagram_parse_fallback(diagram_type, issue.message)
            };
            Ok(SemanticConstruction {
                model: Err(err),
                #[cfg(feature = "editor-facts")]
                editor_facts,
            })
        }
    }
}

#[cfg(feature = "compat-json")]
pub(crate) fn parse_json_compatibility_model_controlled(
    code: &str,
    meta: &SourcePresentationMetadata,
    control: &OperationControl,
) -> OperationControlResult<Result<crate::family::FamilySemanticModel>> {
    control.checkpoint()?;
    let mut model = match parse_json_model_for_render_controlled(code, meta, control)? {
        Ok(model) => model,
        Err(err) => return Ok(Err(err)),
    };
    sanitize_common_db_fields(&mut model, meta.effective_config.as_config());
    let projected = merman_model::families::json::compat::project_controlled(
        &model,
        &meta.compat_json_metadata(),
        control,
    )?;
    Ok(projected
        .map(crate::json_value::ManagedJson::from)
        .map(crate::family::FamilySemanticModel::Json)
        .map_err(Into::into))
}

#[cfg(all(feature = "compat-json", feature = "editor-facts"))]
pub(crate) fn parse_json_and_editor_facts(
    code: &str,
    meta: &SourcePresentationMetadata,
    control: &OperationControl,
) -> OperationControlResult<crate::family::CombinedSemanticParse> {
    let built = construct_json_model_controlled(
        code,
        &meta.diagram_type,
        meta.effective_config.as_config(),
        meta.title.as_deref(),
        meta.effective_config.compatibility_policy(),
        EditorFactsDemand::Capture,
        control,
    )?;
    let editor_facts = built
        .editor_facts
        .expect("combined parsing requests editor facts");
    let construction = match built.model {
        Ok(mut model) => {
            sanitize_common_db_fields(&mut model, meta.effective_config.as_config());
            Ok((model, editor_facts))
        }
        Err(err) => Err(crate::family::CombinedSemanticFailure::new(
            err,
            Some(editor_facts),
        )),
    };
    crate::family::CombinedSemanticParse::from_construction_controlled(
        construction,
        control,
        |(model, editor_facts)| {
            let projected = merman_model::families::json::compat::project_controlled(
                &model,
                &meta.compat_json_metadata(),
                control,
            )?
            .map(Into::into)
            .map_err(Into::into);
            Ok((projected, editor_facts))
        },
        crate::family::CombinedSemanticFailure::into_parts,
    )
}

#[cfg(feature = "lean-presentation")]
pub(crate) fn parse_json_model_for_render_controlled(
    code: &str,
    meta: &SourcePresentationMetadata,
    control: &OperationControl,
) -> OperationControlResult<Result<JsonDiagramModel>> {
    Ok(construct_json_model_controlled(
        code,
        &meta.diagram_type,
        meta.effective_config.as_config(),
        meta.title.as_deref(),
        meta.effective_config.compatibility_policy(),
        #[cfg(feature = "editor-facts")]
        EditorFactsDemand::Omit,
        control,
    )?
    .model)
}

pub(crate) fn parse_json_semantic_model_controlled(
    code: &str,
    meta: &crate::SemanticMetadata,
    compatibility_policy: CompatibilityPolicy,
    #[cfg(feature = "editor-facts")] editor_demand: EditorFactsDemand,
    control: &OperationControl,
) -> OperationControlResult<SemanticConstruction<JsonDiagramModel>> {
    Ok(construct_json_model_controlled(
        code,
        &meta.diagram_type,
        &meta.semantic_config,
        meta.title.as_deref(),
        compatibility_policy,
        #[cfg(feature = "editor-facts")]
        editor_demand,
        control,
    )?
    .map_model(|mut model| {
        sanitize_common_db_fields(&mut model, &meta.semantic_config);
        model
    }))
}
