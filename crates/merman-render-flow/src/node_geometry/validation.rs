use merman_model::families::flowchart::{FlowNode, FlowchartModel};
use merman_render_core::{Error, Result};

use crate::{
    shape_geometry::details::{asset_icon_size, icon_circle_diameter},
    shapes::FlowchartShape,
};

pub fn resolve_flowchart_shape(name: &str) -> Result<FlowchartShape> {
    FlowchartShape::resolve(name).ok_or_else(|| Error::InvalidModel {
        message: format!("No such shape: {name}. Please check your syntax."),
    })
}

pub fn validate_flowchart_model_shapes(model: &FlowchartModel) -> Result<()> {
    for node in &model.nodes {
        resolve_flowchart_shape(node.layout_shape.as_deref().unwrap_or("squareRect"))?;
    }
    Ok(())
}

pub fn validate_flowchart_node_asset_dimensions(node: &FlowNode) -> Result<()> {
    validated_flowchart_node_shape(node).map(|_| ())
}

#[doc(hidden)]
pub fn validated_flowchart_node_shape(node: &FlowNode) -> Result<FlowchartShape> {
    let shape = resolve_flowchart_shape(node.layout_shape.as_deref().unwrap_or("squareRect"))?;
    if let Some(message) = asset_dimension_error(
        shape,
        node.img.as_deref(),
        node.icon.as_deref(),
        node.asset_width,
        node.asset_height,
    ) {
        return Err(Error::InvalidModel {
            message: format!("Flowchart node {} has {message}", node.id),
        });
    }
    Ok(shape)
}

pub(super) fn asset_dimension_error(
    shape: FlowchartShape,
    image: Option<&str>,
    icon: Option<&str>,
    width: Option<f64>,
    height: Option<f64>,
) -> Option<String> {
    if let Some(name) = shape.non_finite_asset_dimension(image, width, height) {
        return Some(format!("non-finite asset {name}"));
    }
    if shape.is_icon() {
        for (name, dimension) in [("width", width), ("height", height)] {
            if dimension.is_some_and(|value| value < 0.0) {
                return Some(format!("negative asset {name}"));
            }
        }
        if shape == FlowchartShape::IconCircle
            && icon.is_some_and(|icon| !icon.trim().is_empty())
            && !icon_circle_diameter(asset_icon_size(width, height)).is_finite()
        {
            return Some("non-finite icon diameter".into());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rejects_negative_and_overflowing_icon_dimensions_before_layout() {
        for size in [-100.0, 1.5e308] {
            let node: FlowNode = serde_json::from_value(json!({
                "id": "A", "layoutShape": "iconCircle", "icon": "fa:bell",
                "assetWidth": size, "assetHeight": size
            }))
            .unwrap();
            assert!(
                matches!(
                    validate_flowchart_node_asset_dimensions(&node),
                    Err(Error::InvalidModel { .. })
                ),
                "size {size}"
            );
        }
    }

    #[test]
    fn negative_image_dimensions_keep_the_image_sizing_fallback() {
        let node: FlowNode = serde_json::from_value(json!({
            "id": "A", "layoutShape": "imageSquare", "img": "asset.png",
            "assetWidth": -100.0, "assetHeight": -100.0
        }))
        .unwrap();
        validate_flowchart_node_asset_dimensions(&node).unwrap();
    }
}
