use merman::svg::{
    CssOverridePolicy, NativeMathFallbackPolicy, RootBackgroundPostprocessor,
    ScopedCssPostprocessor, SvgPipeline, SvgRenderOptions,
};
use merman::{DiagramFamilyId, OperationControl, Renderer};

const SOURCE: &str = r#"flowchart TD
    Mermaid --> Pipeline[Host output pipeline]
    Pipeline --> Preview[resvg-safe preview]
"#;

const HOST_CSS: &str = r#"
.node rect,
.node polygon,
.node path {
  stroke: #38bdf8;
  stroke-width: 2px;
}
.merman-foreignobject-fallback-text {
  fill: #e5e7eb;
}
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pipeline = SvgPipeline::resvg_safe()
        .with_native_math_fallback(NativeMathFallbackPolicy::FallbackToSourceText)
        .with_postprocessor(RootBackgroundPostprocessor::new("#111827"))
        .with_family_postprocessor(
            DiagramFamilyId::FLOWCHART,
            ScopedCssPostprocessor::new(HOST_CSS)
                .with_override_policy(CssOverridePolicy::StripExistingImportant),
        );
    let renderer = Renderer::builder().with_svg_pipeline(pipeline).build()?;
    let request = renderer
        .default_svg_request()
        .with_options(SvgRenderOptions {
            diagram_id: Some("custom-svg-pipeline-example".into()),
            ..Default::default()
        });
    let svg = renderer.render_svg_with(SOURCE, request, OperationControl::new())?;
    print!("{}", svg.svg());
    Ok(())
}
