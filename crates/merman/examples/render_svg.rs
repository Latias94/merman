use merman::Renderer;

const SOURCE: &str = r#"flowchart LR
    Source[Mermaid source] --> Merman --> Svg[SVG string]
"#;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let svg = Renderer::new().render_svg(SOURCE)?;
    print!("{}", svg.svg());
    Ok(())
}
