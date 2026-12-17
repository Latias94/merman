use super::BindingEngine;
#[cfg(feature = "analysis")]
use crate::artifact_contract::ValidatedArtifactContract;
use crate::{BindingError, OperationKey, common};
use merman::OperationControl;
#[cfg(any(feature = "analysis", feature = "compat-json"))]
use merman::OperationPhase;
#[cfg(feature = "analysis")]
use merman_analysis::Analyzer;
#[cfg(feature = "analysis")]
use std::sync::Arc;

#[cfg(test)]
thread_local! {
    pub(super) static SEMANTIC_ENGINE_MATERIALIZATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl BindingEngine {
    pub fn parse_json(&self, source: &[u8]) -> Result<Vec<u8>, BindingError> {
        self.execute_data(crate::BindingOperationRequest::new("semantic-json", source))
    }

    pub(crate) fn parse_json_data_controlled(
        &self,
        source: &[u8],
        control: &OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        self.semantic
            .get_or_init(|| self.semantic_config.clone().materialize())
            .parse_json_controlled(source, control)
    }

    pub(crate) fn execute_cached_analysis(
        &self,
        operation: OperationKey,
        source: &[u8],
        uri: Option<&[u8]>,
        control: &OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        #[cfg(feature = "analysis")]
        let full_analyzer =
            (operation != OperationKey::ValidationJson).then(|| self.full_analysis_analyzer());

        dispatch_analysis(
            operation,
            #[cfg(feature = "analysis")]
            full_analyzer.as_ref().unwrap_or(&self.analyzer),
            source,
            uri,
            control,
        )
    }

    pub(super) fn execute_analysis_projection(
        &self,
        operation: OperationKey,
        #[cfg(feature = "analysis")] options: merman_analysis::AnalysisOptions,
        #[cfg(feature = "analysis")] compatibility_policy: merman::CompatibilityPolicy,
        source: &[u8],
        uri: Option<&[u8]>,
        control: &OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        #[cfg(feature = "analysis")]
        let analyzer = Analyzer::with_options_and_policy(
            analysis_projection_options(
                options,
                operation != OperationKey::ValidationJson,
                &self.artifact_contract,
            ),
            compatibility_policy,
        );
        let data = dispatch_analysis(
            operation,
            #[cfg(feature = "analysis")]
            &analyzer,
            source,
            uri,
            control,
        )?;
        #[cfg(feature = "analysis")]
        control
            .checkpoint_at(OperationPhase::Postprocess)
            .map_err(BindingError::cancelled)?;
        Ok(data)
    }

    pub fn analyze_json(&self, source: &[u8]) -> Result<Vec<u8>, BindingError> {
        self.execute_data(crate::BindingOperationRequest::new("analysis-json", source))
    }

    #[cfg(feature = "analysis")]
    fn full_analysis_analyzer(&self) -> Analyzer {
        let options = analysis_projection_options(
            self.analyzer.options().clone(),
            true,
            &self.artifact_contract,
        );
        self.analyzer
            .with_diagnostic_policy(options.diagnostic_policy().clone())
    }

    pub fn analysis_facts_json(&self, source: &[u8]) -> Result<Vec<u8>, BindingError> {
        self.execute_data(crate::BindingOperationRequest::new(
            "analysis-facts-json",
            source,
        ))
    }

    pub fn analyze_document_json(
        &self,
        source: &[u8],
        uri: &[u8],
    ) -> Result<Vec<u8>, BindingError> {
        self.execute_data(
            crate::BindingOperationRequest::new("document-analysis-json", source).with_uri(uri),
        )
    }

    pub fn analyze_document_facts_json(
        &self,
        source: &[u8],
        uri: &[u8],
    ) -> Result<Vec<u8>, BindingError> {
        self.execute_data(
            crate::BindingOperationRequest::new("document-analysis-facts-json", source)
                .with_uri(uri),
        )
    }

    pub fn validate_json(&self, source: &[u8]) -> Result<Vec<u8>, BindingError> {
        self.execute_data(crate::BindingOperationRequest::new(
            "validation-json",
            source,
        ))
    }
}

fn dispatch_analysis(
    operation: OperationKey,
    #[cfg(feature = "analysis")] analyzer: &Analyzer,
    source: &[u8],
    uri: Option<&[u8]>,
    control: &OperationControl,
) -> Result<Vec<u8>, BindingError> {
    #[cfg(feature = "analysis")]
    {
        match operation {
            OperationKey::AnalysisJson => analyze_json_with(analyzer, source, control),
            OperationKey::AnalysisFactsJson => analyze_facts_json_with(analyzer, source, control),
            OperationKey::ValidationJson => validate_json_with(analyzer, source, control),
            OperationKey::DocumentAnalysisJson => analyze_document_json_with(
                analyzer,
                source,
                uri.expect("validated document URI presence"),
                control,
            ),
            OperationKey::DocumentAnalysisFactsJson => analyze_document_facts_json_with(
                analyzer,
                source,
                uri.expect("validated document URI presence"),
                control,
            ),
            _ => unreachable!("analysis projection requires an analysis operation"),
        }
    }
    #[cfg(not(feature = "analysis"))]
    {
        let _ = (source, uri, control);
        let subject = match operation {
            OperationKey::AnalysisJson => "analysis",
            OperationKey::AnalysisFactsJson => "analysis facts",
            OperationKey::ValidationJson => "validation",
            OperationKey::DocumentAnalysisJson => "document analysis",
            OperationKey::DocumentAnalysisFactsJson => "document analysis facts",
            _ => unreachable!("analysis projection requires an analysis operation"),
        };
        Err(common::feature_required_error(subject, "analysis"))
    }
}

/// Legacy analysis/facts DTOs include fixes only for a host that explicitly exposes them.
/// Validation remains diagnostic-only even in a fully compiled product.
#[cfg(feature = "analysis")]
pub(super) fn analysis_projection_options(
    options: merman_analysis::AnalysisOptions,
    full_dto: bool,
    artifact: &ValidatedArtifactContract,
) -> merman_analysis::AnalysisOptions {
    #[cfg(feature = "fixes")]
    if full_dto && artifact.exposes_capability(crate::CapabilityKey::Fixes) {
        return options.with_fix_generation(merman_analysis::FixGeneration::Generate);
    }
    let _ = (full_dto, artifact);
    options.with_fix_generation(merman_analysis::FixGeneration::Omit)
}

#[cfg(feature = "analysis")]
fn analyze_json_with(
    analyzer: &Analyzer,
    source: &[u8],
    control: &OperationControl,
) -> Result<Vec<u8>, BindingError> {
    let source = common::source_text_utf8(source)?;
    let cancellation = merman_analysis::AnalysisCancellationToken::from_operation_control(control);
    analyzer
        .analyze_cancellable(Arc::from(source), &cancellation)
        .map_err(|error| analysis_cancelled(error, &cancellation))?
        .to_json_bytes()
        .map_err(common::internal_json_error)
}

#[cfg(feature = "analysis")]
fn analyze_facts_json_with(
    analyzer: &Analyzer,
    source: &[u8],
    control: &OperationControl,
) -> Result<Vec<u8>, BindingError> {
    let source = common::source_text_utf8(source)?;
    let cancellation = merman_analysis::AnalysisCancellationToken::from_operation_control(control);
    analyzer
        .analyze_facts_cancellable(Arc::from(source), &cancellation)
        .map_err(|error| analysis_cancelled(error, &cancellation))?
        .to_json_bytes()
        .map_err(common::internal_json_error)
}

#[cfg(feature = "analysis")]
fn analyze_document_json_with(
    analyzer: &Analyzer,
    source: &[u8],
    uri: &[u8],
    control: &OperationControl,
) -> Result<Vec<u8>, BindingError> {
    let source = common::source_text_utf8(source)?;
    let uri = common::source_text_utf8(uri)?;
    let descriptor = common::source_descriptor_for_uri(uri);
    let cancellation = merman_analysis::AnalysisCancellationToken::from_operation_control(control);
    analyzer
        .analyze_source_cancellable(Arc::from(source), descriptor, &cancellation)
        .map_err(|error| analysis_cancelled(error, &cancellation))?
        .to_json_bytes()
        .map_err(common::internal_json_error)
}

#[cfg(feature = "analysis")]
fn analyze_document_facts_json_with(
    analyzer: &Analyzer,
    source: &[u8],
    uri: &[u8],
    control: &OperationControl,
) -> Result<Vec<u8>, BindingError> {
    let source = common::source_text_utf8(source)?;
    let uri = common::source_text_utf8(uri)?;
    let descriptor = common::source_descriptor_for_uri(uri);
    let cancellation = merman_analysis::AnalysisCancellationToken::from_operation_control(control);
    analyzer
        .analyze_source_facts_cancellable(Arc::from(source), descriptor, &cancellation)
        .map_err(|error| analysis_cancelled(error, &cancellation))?
        .to_json_bytes()
        .map_err(common::internal_json_error)
}

#[cfg(feature = "analysis")]
fn validate_json_with(
    analyzer: &Analyzer,
    source: &[u8],
    control: &OperationControl,
) -> Result<Vec<u8>, BindingError> {
    let source = common::source_text_utf8(source)?;
    let cancellation = merman_analysis::AnalysisCancellationToken::from_operation_control(control);
    let payload = analyzer
        .analyze_cancellable(Arc::from(source), &cancellation)
        .map_err(|error| analysis_cancelled(error, &cancellation))?;
    cancellation
        .checkpoint()
        .map_err(|error| analysis_cancelled(error, &cancellation))?;
    common::validation_payload_json_from_analysis(&payload)
}

#[cfg(feature = "analysis")]
fn analysis_cancelled(
    _: merman_analysis::AnalysisCancelled,
    cancellation: &merman_analysis::AnalysisCancellationToken,
) -> BindingError {
    BindingError::cancelled(cancellation.operation_cancellation().unwrap_or(
        merman::OperationCancelled {
            phase: OperationPhase::Analysis,
            reason: merman::CancelReason::Requested,
        },
    ))
}

#[derive(Clone)]
pub(super) struct SemanticOperationConfig {
    #[cfg(feature = "compat-json")]
    runtime_policy: merman::model::runtime::RuntimePolicy,
    #[cfg(feature = "compat-json")]
    compatibility_policy: merman::CompatibilityPolicy,
    #[cfg(feature = "compat-json")]
    site_config: Option<merman::MermaidConfig>,
    #[cfg(feature = "compat-json")]
    parse_options: merman::ParseOptions,
    #[cfg(feature = "compat-json")]
    resources: merman::model::resources::InputResourcePolicy,
}

impl SemanticOperationConfig {
    pub(super) fn compile(
        options: &common::BindingOptions,
        runtime_policy: merman::model::runtime::RuntimePolicy,
    ) -> Result<Self, BindingError> {
        let compatibility_policy = common::binding_compatibility_policy(options)?;
        let site_config = common::binding_site_config(options)?;
        let parse_options = if options
            .parse
            .as_ref()
            .and_then(|parse| parse.suppress_errors)
            .unwrap_or(false)
        {
            merman::ParseOptions::lenient()
        } else {
            merman::ParseOptions::strict()
        };
        let resources = common::binding_input_resource_policy(options.analysis.resources.as_ref())?;
        #[cfg(not(feature = "compat-json"))]
        let _ = (
            runtime_policy,
            compatibility_policy,
            site_config,
            parse_options,
            resources,
        );
        Ok(Self {
            #[cfg(feature = "compat-json")]
            runtime_policy,
            #[cfg(feature = "compat-json")]
            compatibility_policy,
            #[cfg(feature = "compat-json")]
            site_config,
            #[cfg(feature = "compat-json")]
            parse_options,
            #[cfg(feature = "compat-json")]
            resources,
        })
    }

    pub(super) fn materialize(self) -> SemanticOperationEngine {
        #[cfg(test)]
        SEMANTIC_ENGINE_MATERIALIZATIONS.with(|count| count.set(count.get() + 1));
        #[cfg(feature = "compat-json")]
        {
            let mut engine = merman::MermaidEngine::new()
                .with_compatibility_policy(self.compatibility_policy)
                .with_runtime_policy(self.runtime_policy);
            if let Some(site_config) = self.site_config {
                engine = engine
                    .with_site_config(merman::SourcePresentationConfig::from_config(site_config));
            }
            SemanticOperationEngine {
                engine,
                parse_options: self.parse_options,
                resources: self.resources,
            }
        }
        #[cfg(not(feature = "compat-json"))]
        {
            SemanticOperationEngine {}
        }
    }
}

#[derive(Clone)]
pub(super) struct SemanticOperationEngine {
    #[cfg(feature = "compat-json")]
    engine: merman::MermaidEngine,
    #[cfg(feature = "compat-json")]
    parse_options: merman::ParseOptions,
    #[cfg(feature = "compat-json")]
    resources: merman::model::resources::InputResourcePolicy,
}

impl SemanticOperationEngine {
    pub(super) fn parse_json_controlled(
        &self,
        source: &[u8],
        control: &OperationControl,
    ) -> Result<Vec<u8>, BindingError> {
        #[cfg(feature = "compat-json")]
        {
            control
                .checkpoint_at(OperationPhase::Parse)
                .map_err(BindingError::cancelled)?;
            let source = common::source_text(source)?;
            self.resources
                .check_source_bytes(source)
                .map_err(common::input_resource_limit_error)?;
            let classify_error = |error| common::core_error(error, self.resources.profile());
            let parsed = match self.engine.parse_diagram_for_render_model_controlled_sync(
                source,
                self.parse_options,
                control,
            ) {
                Err(error) => return Err(BindingError::cancelled(error)),
                Ok(result) => result.map_err(classify_error)?,
            }
            .ok_or_else(common::no_diagram_error)?;

            control
                .checkpoint_at(OperationPhase::Semantic)
                .map_err(BindingError::cancelled)?;

            self.resources
                .check_model_complexity(
                    merman::model::resources::model_complexity_from_render_model(parsed.model()),
                )
                .map_err(common::input_resource_limit_error)?;

            let model = parsed
                .compatibility_json_controlled(control)
                .map_err(BindingError::cancelled)?
                .map_err(classify_error)?;
            control
                .checkpoint_at(OperationPhase::Postprocess)
                .map_err(BindingError::cancelled)?;
            let mut output = Vec::new();
            model
                .write_json_controlled(&mut output, &control.for_phase(OperationPhase::Postprocess))
                .map_err(BindingError::cancelled)?
                .map_err(common::internal_json_error)?;
            Ok(output)
        }
        #[cfg(not(feature = "compat-json"))]
        {
            let _ = (source, control);
            Err(BindingError::unsupported_operation(
                "operation `semantic-json` requires the `compat-json` feature",
            ))
        }
    }
}
