//! Rendering primitives for Mermaid graph diagram families.

#![forbid(unsafe_code)]

#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-class",
    feature = "diagram-er",
    feature = "diagram-git-graph",
    feature = "diagram-mindmap",
    feature = "diagram-requirement",
    feature = "diagram-state",
    feature = "diagram-usecase",
))]
fn require_rough_svg(diagram_type: &str, requested: bool) -> merman_render_core::Result<()> {
    if requested && !cfg!(feature = "rough-svg") {
        return Err(merman_render_core::Error::MissingCapability {
            capability: merman_render_core::RenderCapability::RoughSvg,
            diagram_type: diagram_type.to_owned(),
        });
    }
    Ok(())
}

#[cfg(all(
    not(feature = "rough-svg"),
    any(
        feature = "diagram-class",
        feature = "diagram-requirement",
        feature = "diagram-er",
        feature = "diagram-usecase",
        feature = "diagram-state"
    )
))]
fn rect_path(x: f64, y: f64, width: f64, height: f64) -> String {
    format!("M{x} {y}H{}V{}H{x}Z", x + width, y + height)
}

#[cfg(feature = "diagram-architecture")]
#[doc(hidden)]
pub mod architecture;

#[cfg(feature = "diagram-c4")]
#[doc(hidden)]
pub mod c4;

#[cfg(all(feature = "diagram-c4", feature = "native-compact"))]
pub use c4::with_c4_compact_scene;

#[cfg(feature = "diagram-class")]
#[doc(hidden)]
pub mod class;

#[cfg(all(
    feature = "layout-dagre",
    any(feature = "diagram-class", feature = "diagram-state")
))]
#[doc(hidden)]
pub mod dagre_debug;

#[cfg(feature = "diagram-er")]
#[doc(hidden)]
pub mod er;

#[cfg(feature = "diagram-git-graph")]
#[doc(hidden)]
pub mod gitgraph;

#[cfg(all(
    feature = "layout-grid",
    any(feature = "diagram-er", feature = "diagram-requirement")
))]
mod grid_edges;

#[cfg(any(
    feature = "diagram-er",
    all(
        feature = "layout-grid",
        any(
            feature = "diagram-requirement",
            feature = "diagram-state",
            feature = "diagram-usecase"
        )
    )
))]
mod label_rect;

#[cfg(feature = "diagram-mindmap")]
#[doc(hidden)]
pub mod mindmap;

#[cfg(feature = "diagram-requirement")]
#[doc(hidden)]
pub mod requirement;

#[cfg(feature = "diagram-state")]
#[doc(hidden)]
pub mod state;

#[cfg(all(
    test,
    any(
        feature = "diagram-class",
        feature = "diagram-requirement",
        feature = "diagram-usecase"
    )
))]
mod test_support;

#[cfg(feature = "diagram-usecase")]
#[doc(hidden)]
pub mod usecase;

#[cfg(all(
    feature = "native-compact",
    any(
        feature = "diagram-class",
        feature = "diagram-er",
        feature = "diagram-state"
    )
))]
fn compact_path_commands(
    path: &kurbo::BezPath,
    offset: kurbo::Vec2,
) -> Vec<merman_render_core::paint_scene::ScenePathCommand> {
    use kurbo::PathEl;
    use merman_render_core::paint_scene::ScenePathCommand;

    let at = |point: kurbo::Point| [point.x + offset.x, point.y + offset.y];
    let mut subpath_start = None;
    let mut current = None;
    path.elements()
        .iter()
        .filter_map(|element| {
            let (command, end) = match *element {
                PathEl::MoveTo(end) => {
                    let end = at(end);
                    subpath_start = Some(end);
                    (ScenePathCommand::MoveTo(end), end)
                }
                PathEl::LineTo(end) => {
                    let end = at(end);
                    if current == Some(end) {
                        return None;
                    }
                    (ScenePathCommand::LineTo(end), end)
                }
                PathEl::QuadTo(control, end) => {
                    let end = at(end);
                    (
                        ScenePathCommand::QuadTo {
                            control: at(control),
                            end,
                        },
                        end,
                    )
                }
                PathEl::CurveTo(first, second, end) => {
                    let end = at(end);
                    (
                        ScenePathCommand::CubicTo {
                            control1: at(first),
                            control2: at(second),
                            end,
                        },
                        end,
                    )
                }
                PathEl::ClosePath => {
                    current = subpath_start;
                    return Some(ScenePathCommand::Close);
                }
            };
            current = Some(end);
            Some(command)
        })
        .collect()
}
