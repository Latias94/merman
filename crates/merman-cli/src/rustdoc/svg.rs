use crate::error::CliError;
use crate::resources::ResolvedResourcePolicy;
use merman::svg::{RenderEnvironment, SvgPipeline, validate_static_inline_svg};

pub(super) fn static_inline_pipeline(id_prefix: impl Into<String>) -> SvgPipeline {
    SvgPipeline::parity().with_static_inline_contract(id_prefix)
}

pub(super) fn static_inline_unrebased_pipeline() -> SvgPipeline {
    SvgPipeline::parity().with_static_inline_unrebased()
}

pub(super) fn rebase_static_inline_svg(
    svg: &str,
    id_prefix: impl Into<String>,
    resources: &ResolvedResourcePolicy,
    control: &merman::OperationControl,
) -> Result<String, CliError> {
    let session = RenderEnvironment::deterministic()
        .with_resource_policy(resources.render_policy())
        .begin_session_with_control(control.clone())
        .map_err(merman::RenderError::from)?;
    let rebased = SvgPipeline::parity()
        .with_rebased_ids(id_prefix)
        .process_to_string(svg, &session)
        .map_err(merman::RenderError::from)?;
    validate_static_inline_svg(&rebased, &session).map_err(merman::RenderError::from)?;
    Ok(rebased)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resources() -> ResolvedResourcePolicy {
        ResolvedResourcePolicy::for_profile(merman::model::resources::CLI_DEFAULT_RESOURCE_PROFILE)
    }

    #[test]
    fn rustdoc_pipeline_converts_safe_foreign_objects_before_strict_validation() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml">Safe label</div></foreignObject></svg>"#;

        let control = merman::OperationControl::new();
        let session = RenderEnvironment::deterministic()
            .with_resource_policy(resources().render_policy())
            .begin_session_with_control(control.clone())
            .unwrap();
        let output = static_inline_pipeline("rustdoc-test")
            .process_to_string(svg, &session)
            .unwrap();

        assert!(output.contains("Safe label"), "{output}");
        assert!(!output.contains("foreignObject"), "{output}");
        validate_static_inline_svg(&output, &session).unwrap();
    }

    #[test]
    fn rustdoc_pipeline_rejects_unsafe_renderer_output_before_lossy_sanitizers() {
        let cases = [
            (
                r#"<svg xmlns="http://www.w3.org/2000/svg"><script/></svg>"#,
                "forbidden <script>",
            ),
            (
                r#"<svg xmlns="http://www.w3.org/2000/svg"><g onclick="run()"/></svg>"#,
                "event attribute",
            ),
            (
                r#"<svg xmlns="http://www.w3.org/2000/svg"><image href="https://example.test/a.png"/></svg>"#,
                "non-local resource",
            ),
            (
                r#"<svg xmlns="http://www.w3.org/2000/svg"><style>@import url(https://example.test/a.css);</style></svg>"#,
                "forbidden CSS @import",
            ),
            (
                r#"<svg xmlns="http://www.w3.org/2000/svg"><path background="url(https://tracker.test/a.png)"/></svg>"#,
                "non-local CSS URL",
            ),
            (
                r#"<svg xmlns="http://www.w3.org/2000/svg"><path background-image="url(https://tracker.test/a.png)"/></svg>"#,
                "non-local CSS URL",
            ),
        ];

        for (svg, expected) in cases {
            let control = merman::OperationControl::new();
            let session = RenderEnvironment::deterministic()
                .with_resource_policy(resources().render_policy())
                .begin_session_with_control(control.clone())
                .unwrap();
            let error = static_inline_pipeline("rustdoc-test")
                .process_to_string(svg, &session)
                .unwrap_err();

            assert!(error.to_string().contains(expected), "{error}");
        }
    }

    #[test]
    fn unrebased_pipeline_followed_by_rebase_matches_direct_static_inline_pipeline() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" id="merman-rustdoc"><style>#merman-rustdoc [id="merman-rustdoc-arrowhead"] { fill: red; }</style><defs><marker id="merman-rustdoc-arrowhead"/></defs><foreignObject width="80" height="24"><div xmlns="http://www.w3.org/1999/xhtml">Safe label</div></foreignObject><path marker-end="url(#merman-rustdoc-arrowhead)"/></svg>"##;
        let control = merman::OperationControl::new();
        let policy = resources();
        let session = RenderEnvironment::deterministic()
            .with_resource_policy(policy.render_policy())
            .begin_session_with_control(control.clone())
            .unwrap();

        let direct = static_inline_pipeline("rustdoc-test-light")
            .process_to_string(svg, &session)
            .unwrap();
        let unrebased = static_inline_unrebased_pipeline()
            .process_to_string(svg, &session)
            .unwrap();
        let rebased =
            rebase_static_inline_svg(&unrebased, "rustdoc-test-light", &policy, &control).unwrap();

        assert_eq!(rebased, direct);
    }
}
