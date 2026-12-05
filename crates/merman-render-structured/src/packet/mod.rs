//! Packet layout, presentation binding, and SVG emission.

use merman_model::families::packet::PacketDiagramModel;

#[cfg(feature = "native-compact")]
mod compact;
mod config;
mod layout;
mod model;
mod style;
mod svg;

#[cfg(feature = "native-compact")]
pub use compact::with_packet_compact_scene;
pub use layout::{
    layout_packet_diagram_typed, layout_packet_diagram_typed_controlled, prepare_packet_diagram,
};
pub use model::{PacketBlockLayout, PacketDiagramLayout, PacketWordLayout};
pub use style::PacketStyle;
pub use svg::render_packet_svg;

fn terminal_title<'a>(
    model: &'a PacketDiagramModel,
    diagram_title: Option<&'a str>,
) -> Option<&'a str> {
    model
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .or_else(|| {
            diagram_title
                .map(str::trim)
                .filter(|title| !title.is_empty())
        })
}
