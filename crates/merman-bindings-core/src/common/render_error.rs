//! Shared classification of renderer failures at the binding boundary.

use super::{
    BindingDiagnosticErrorDetails, BindingError, BindingResourceLimitCause, BindingStatus,
    runtime_policy_error,
};
#[cfg(all(feature = "lean-compact-svg", not(feature = "svg-slim")))]
use merman::scene::RenderError as SceneRenderError;
#[cfg(feature = "svg-slim")]
use merman::svg::RenderError as SceneRenderError;

#[cfg(feature = "svg-slim")]
pub(crate) fn classify_render_error(
    err: merman::RenderError,
    profile: merman::model::resources::ResourceProfile,
) -> BindingError {
    classify_render_error_for_target(err, profile, false, None)
}

pub(crate) fn classify_render_error_for_target(
    err: merman::RenderError,
    profile: merman::model::resources::ResourceProfile,
    is_svg_target: bool,
    layout_field: Option<&str>,
) -> BindingError {
    match err {
        #[cfg(feature = "native-fonts")]
        merman::RenderError::NativeFont(merman::svg::export::NativeFontError::Operation(error)) => {
            classify_render_error(
                SceneRenderError::OperationResourceTerminal(error).into(),
                profile,
            )
        }
        #[cfg(feature = "native-fonts")]
        merman::RenderError::NativeFont(error) => {
            if let Some((id, actual, limit)) = error.resource_limit() {
                BindingError::resource_limit(
                    "native-font-measurement",
                    id,
                    actual,
                    limit,
                    profile.id(),
                    error.to_string(),
                )
            } else {
                BindingError::new(BindingStatus::RenderError, error.to_string())
            }
        }
        merman::RenderError::Cancelled(err) => BindingError::cancelled(err),
        merman::RenderError::NoDiagram => super::no_diagram_error(),
        merman::RenderError::Parse(err) => crate::common::parse_error(err),
        #[cfg(any(feature = "svg-slim", feature = "ascii"))]
        merman::RenderError::Theme(err) => crate::native_theme::compile_error("theme", err),
        merman::RenderError::ResourceLimitExceeded(err) => BindingError::resource_limit_with_cause(
            match err.cause {
                merman::render::ResourceLimitCause::Ceiling => BindingResourceLimitCause::Ceiling,
                merman::render::ResourceLimitCause::ArithmeticOverflow => {
                    BindingResourceLimitCause::ArithmeticOverflow
                }
            },
            err.phase,
            err.id,
            err.actual,
            err.maximum,
            err.provenance
                .as_ref()
                .and_then(|provenance| provenance.profile)
                .unwrap_or(profile)
                .id(),
            err.to_string(),
        ),
        merman::RenderError::Svg(err @ SceneRenderError::MissingCapability { capability, .. }) => {
            BindingError::missing_capability(capability.id(), err.to_string())
        }
        merman::RenderError::Svg(
            ref err @ SceneRenderError::UnsupportedLayoutBackend {
                ref diagram_type, ..
            },
        ) => {
            let mut diagnostic =
                BindingDiagnosticErrorDetails::new("merman.render.unsupported_layout_backend")
                    .with_diagram_type(diagram_type);
            if let Some(field) = layout_field {
                diagnostic = diagnostic.with_field(field);
            }
            BindingError::unsupported_operation(err.to_string()).with_diagnostic_details(diagnostic)
        }
        merman::RenderError::Svg(err @ SceneRenderError::UnsupportedLayoutConstruct { .. }) => {
            BindingError::unsupported_operation(err.to_string()).with_diagnostic_details(
                BindingDiagnosticErrorDetails::new("merman.render.unsupported_layout_construct"),
            )
        }
        merman::RenderError::Svg(err @ SceneRenderError::UnsupportedSvgOutputProfile { .. }) => {
            if is_svg_target {
                unsupported_svg_output_profile(err)
            } else {
                BindingError::new(BindingStatus::RenderError, err.to_string())
                    .with_diagnostic_details(profile_diagnostic())
            }
        }
        merman::RenderError::Svg(err @ SceneRenderError::InvalidIconOutput { .. }) => {
            BindingError::new(BindingStatus::InvalidArgument, err.to_string())
        }
        merman::RenderError::Svg(err @ SceneRenderError::IconProcessing { .. }) => {
            BindingError::internal(err.to_string())
        }
        merman::RenderError::Svg(err) => {
            BindingError::new(BindingStatus::RenderError, err.to_string())
        }
        merman::RenderError::SvgEnvironment(err) => {
            BindingError::new(BindingStatus::InvalidArgument, err.to_string())
        }
        #[cfg(feature = "svg-slim")]
        merman::RenderError::TargetAdmission(err) => {
            BindingError::new(BindingStatus::RenderError, err.to_string())
        }
        merman::RenderError::PortabilityUnavailableForTarget { target } => {
            BindingError::invalid_argument(format!(
                "render target `{target}` does not support RequirePortable portability admission"
            ))
        }
        merman::RenderError::RuntimePolicy(err) => runtime_policy_error(err),
        #[cfg(any(
            feature = "png",
            feature = "jpeg",
            feature = "pdf",
            feature = "outlined-svg"
        ))]
        merman::RenderError::Export(err) => match err.into_operation_terminal() {
            Ok(terminal) => classify_render_error(
                SceneRenderError::OperationResourceTerminal(terminal).into(),
                profile,
            ),
            Err(err) => match err.resource_limit_details() {
                Some(details) => BindingError::resource_limit_with_cause(
                    match details.cause {
                        merman::svg::export::ExportResourceLimitCause::Ceiling => {
                            BindingResourceLimitCause::Ceiling
                        }
                        merman::svg::export::ExportResourceLimitCause::ArithmeticOverflow => {
                            BindingResourceLimitCause::ArithmeticOverflow
                        }
                        _ => BindingResourceLimitCause::Ceiling,
                    },
                    details.phase,
                    details.limit_id,
                    details.actual,
                    details.max,
                    err.resource_limit_provenance()
                        .and_then(|provenance| provenance.profile)
                        .unwrap_or(profile)
                        .id(),
                    err.to_string(),
                ),
                None => BindingError::new(BindingStatus::RenderError, err.to_string()),
            },
        },
        merman::RenderError::UnsupportedTarget(target) => BindingError::internal(format!(
            "renderer returned unsupported target `{target}` for an admitted binding operation"
        )),
        _ => BindingError::internal("unknown canonical renderer failure"),
    }
}

#[cfg(feature = "lean-compact-svg")]
pub(crate) fn classify_compact_render_error(
    err: merman::RenderError,
    profile: merman::model::resources::ResourceProfile,
) -> BindingError {
    match err {
        merman::RenderError::NoDiagram => super::no_diagram_error(),
        merman::RenderError::Parse(err) => super::classify_parse_error(err, true),
        merman::RenderError::Svg(
            err @ (SceneRenderError::UnsupportedLayoutAdaptation { .. }
            | SceneRenderError::UnsupportedDiagram { .. }
            | SceneRenderError::UnsupportedNativeThemeFeature { .. }),
        ) => BindingError::unsupported_operation(err.to_string()),
        err => classify_render_error_for_target(err, profile, true, None),
    }
}

pub(crate) fn unsupported_svg_output_profile(error: SceneRenderError) -> BindingError {
    BindingError::unsupported_operation(error.to_string())
        .with_diagnostic_details(profile_diagnostic())
}

fn profile_diagnostic() -> BindingDiagnosticErrorDetails {
    BindingDiagnosticErrorDetails::new("merman.render.unsupported_svg_output_profile")
        .with_field("svg.profile")
}

#[cfg(all(test, feature = "svg-slim"))]
#[test]
fn non_svg_diagnostics_preserve_status() {
    let classify = |err: SceneRenderError| {
        classify_render_error(
            err.into(),
            merman::model::resources::ResourceProfile::Interactive,
        )
    };
    let error = classify(SceneRenderError::UnsupportedLayoutConstruct {
        backend: "shoal",
        construct: "test",
    });
    assert_eq!(error.status(), BindingStatus::UnsupportedOperation);
    assert_eq!(
        error.diagnostic_details().unwrap().code,
        "merman.render.unsupported_layout_construct"
    );
    let error = classify(SceneRenderError::UnsupportedSvgOutputProfile {
        profile: Default::default(),
        reason: "test",
    });
    assert_eq!(error.status(), BindingStatus::RenderError);
    let diagnostic = error.diagnostic_details().unwrap();
    assert_eq!(
        diagnostic.code,
        "merman.render.unsupported_svg_output_profile"
    );
    assert_eq!(diagnostic.field.as_deref(), Some("svg.profile"));
}
