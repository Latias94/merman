use merman::svg::export::{NativeFontContext, bundled_font_data};
use merman::{LayoutBackend, OperationControl, Renderer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let fonts = NativeFontContext::from_font_bytes(
        bundled_font_data(),
        Default::default(),
        &OperationControl::new(),
    )?;
    let renderer = Renderer::builder()
        .with_default_layout(LayoutBackend::Dagre)
        .with_native_font_context(fonts)?
        .build()?;
    let svg = renderer.render_outlined_svg("flowchart LR\nA[Design] --> B[Publish]")?;
    print!("{}", svg.svg());
    Ok(())
}
