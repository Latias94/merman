use merman::Renderer;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source = "---\nconfig:\n  look: classic\n  theme: default\n---\nsequenceDiagram\nClient->>Server: Ready";
    let json = Renderer::new().render_draw_list_json(source)?;
    println!("{json}");
    Ok(())
}
