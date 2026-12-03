//! Config fixtures shared by graph renderer unit tests.

#[cfg(any(feature = "diagram-class", feature = "diagram-usecase"))]
use merman_model::presentation::PresentationConfig;
#[cfg(any(feature = "diagram-class", feature = "diagram-usecase"))]
use merman_model::resources::{InputResourcePolicy, ResourceProfile};
#[cfg(any(feature = "diagram-class", feature = "diagram-usecase"))]
use merman_model::{MermaidConfig, OperationControl};

#[cfg(any(feature = "diagram-class", feature = "diagram-requirement"))]
pub(crate) fn oversized_text_dimensions_session()
-> merman_render_core::text::measurement::TextMeasurementSession {
    use merman_render_core::text::TextMetrics;
    use merman_render_core::text::measurement::{
        HostMeasurementResult, HostTextMeasurement, HostTextMeasurementRequest, HostTextMeasurer,
        MeasurementProfileId, TextMeasurementOperation, TextMeasurementPhase,
        TextMeasurementPolicy, TextMeasurementProfileIdentity, TextMeasurementSession,
    };
    use std::sync::Arc;
    struct OversizedDimensions;

    impl HostTextMeasurer for OversizedDimensions {
        fn measure(&self, request: HostTextMeasurementRequest<'_>) -> HostMeasurementResult {
            Ok(
                (request.operation == TextMeasurementOperation::MermaidCalculateTextDimensions)
                    .then_some(HostTextMeasurement::Metrics(TextMetrics {
                        width: i64::MAX as f64,
                        height: 16.0,
                        line_count: 1,
                    })),
            )
        }
    }

    TextMeasurementSession::new(TextMeasurementPolicy::host_display(
        TextMeasurementProfileIdentity::new(
            MeasurementProfileId::new("oversized-test").unwrap(),
            "1",
        )
        .unwrap(),
        Arc::new(OversizedDimensions),
        [TextMeasurementPhase::SvgBBox],
    ))
}

#[cfg(any(feature = "diagram-class", feature = "diagram-usecase"))]
pub(crate) fn presentation_config(value: serde_json::Value) -> PresentationConfig {
    presentation_config_from_config(MermaidConfig::from_value(value))
}

#[cfg(any(feature = "diagram-class", feature = "diagram-usecase"))]
pub(crate) fn presentation_config_from_config(config: MermaidConfig) -> PresentationConfig {
    PresentationConfig::from_config_controlled(
        config,
        &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
        &OperationControl::new(),
    )
    .unwrap()
    .unwrap()
}
