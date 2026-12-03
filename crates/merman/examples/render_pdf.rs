use merman::svg::export::{NativeFontContext, PdfOptions, PdfPagePolicy, bundled_font_data};
use merman::{OperationControl, PdfRequest, Renderer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args_os()
        .nth(1)
        .unwrap_or_else(|| "diagram.pdf".into());
    let control = OperationControl::new();
    let fonts =
        NativeFontContext::from_font_bytes(bundled_font_data(), Default::default(), &control)?;
    let options = PdfOptions::default()
        .with_font_context(fonts)
        .with_page_policy(PdfPagePolicy::Fixed {
            width_pt: 612.0,
            height_pt: 792.0,
        });
    let request = PdfRequest::default().with_options(options);
    let pdf = Renderer::new().render_pdf_with(
        "sequenceDiagram\nClient->>Server: Ready",
        request,
        control,
    )?;
    std::fs::write(path, pdf.bytes())?;
    Ok(())
}
