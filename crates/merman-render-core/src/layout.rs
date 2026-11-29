//! Shared graph layout projections for renderer families.

use crate::{Bounds, LayoutPoint};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutLabel {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutNode {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub is_cluster: bool,
    #[serde(skip)]
    pub label_width: Option<f64>,
    #[serde(skip)]
    pub label_height: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutCluster {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Mermaid cluster "diff" value used during cluster positioning.
    pub diff: f64,
    /// Mermaid cluster "offsetY" value: title bbox height minus half padding.
    pub offset_y: f64,
    pub title: String,
    pub title_label: LayoutLabel,
    pub requested_dir: Option<String>,
    pub effective_dir: String,
    pub padding: f64,
    pub title_margin_top: f64,
    pub title_margin_bottom: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    #[serde(default)]
    pub from_cluster: Option<String>,
    #[serde(default)]
    pub to_cluster: Option<String>,
    pub points: Vec<LayoutPoint>,
    pub label: Option<LayoutLabel>,
    #[serde(default)]
    pub start_label_left: Option<LayoutLabel>,
    #[serde(default)]
    pub start_label_right: Option<LayoutLabel>,
    #[serde(default)]
    pub end_label_left: Option<LayoutLabel>,
    #[serde(default)]
    pub end_label_right: Option<LayoutLabel>,
    /// Optional SVG marker id for marker-start (e.g. ER cardinality markers).
    #[serde(default)]
    pub start_marker: Option<String>,
    /// Optional SVG marker id for marker-end (e.g. ER cardinality markers).
    #[serde(default)]
    pub end_marker: Option<String>,
    /// Optional SVG dash pattern (e.g. identifying vs non-identifying ER relationships).
    #[serde(default)]
    pub stroke_dasharray: Option<String>,
}

/// Edge geometry prepared by the same family-local route and label decisions as SVG.
///
/// `LayoutEdge::points` precedes endpoint clipping. This projection reports the `data-points`
/// polyline in layout coordinates before later cluster path clipping.
#[derive(Debug, Clone, Serialize)]
pub struct EdgePaintGeometry {
    /// Matches `LayoutEdge::id`.
    pub id: String,
    /// Edge polyline after clipping to the endpoint shapes' ink, and after any swimlane line
    /// hops. This is the exact point list emitted as the `data-points` attribute.
    ///
    /// `None` when the renderer produced no path for this edge (for example an edge with fewer
    /// than two layout points).
    pub points: Option<Vec<LayoutPoint>>,
    /// Center of the edge label in layout coordinates, when the renderer positioned a label.
    pub label_position: Option<LayoutPoint>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SwimlaneDirection {
    #[serde(rename = "TB")]
    Tb,
    #[serde(rename = "LR")]
    Lr,
    #[serde(rename = "BT")]
    Bt,
    #[serde(rename = "RL")]
    Rl,
}

impl SwimlaneDirection {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tb => "TB",
            Self::Lr => "LR",
            Self::Bt => "BT",
            Self::Rl => "RL",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwimlaneTitleRect {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwimlaneLaneLayout {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub padding: f64,
    /// Prepared terminal label width shared by Swimlane layout and SVG rendering.
    pub title_label_width: f64,
    /// Prepared terminal label height shared by Swimlane layout and SVG rendering.
    pub title_label_height: f64,
    #[serde(default)]
    pub content_top: Option<f64>,
    #[serde(default)]
    pub title_rect: Option<SwimlaneTitleRect>,
    #[serde(default)]
    pub requested_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwimlaneNodeLayout {
    pub id: String,
    pub label: String,
    pub label_type: String,
    pub shape: String,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub top_lane_id: Option<String>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub label_width: f64,
    pub label_height: f64,
    pub layer: usize,
    pub order: usize,
    pub is_edge_label: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwimlaneEdgeLayout {
    pub id: String,
    pub from: String,
    pub to: String,
    pub points: Vec<LayoutPoint>,
    #[serde(default)]
    pub label_node_id: Option<String>,
    pub reversed_for_layout: bool,
    pub curve: String,
}

/// Bounds centered nodes, edge paths, and central edge labels after the caller admits the work.
pub fn layout_bounds<'a>(
    nodes: impl IntoIterator<Item = &'a LayoutNode>,
    edges: impl IntoIterator<Item = &'a LayoutEdge>,
) -> Option<Bounds> {
    match layout_bounds_with_charge(nodes, edges, |_| Ok::<(), std::convert::Infallible>(())) {
        Ok(bounds) => bounds,
        Err(never) => match never {},
    }
}

/// Bounds centered nodes, edge paths, and central edge labels, charging each retained part.
pub fn measure_layout_bounds<E>(
    nodes: &[LayoutNode],
    edges: &[LayoutEdge],
    charge: impl FnMut(usize) -> Result<(), E>,
) -> std::result::Result<Option<Bounds>, E> {
    layout_bounds_with_charge(nodes, edges, charge)
}

fn layout_bounds_with_charge<'a, E>(
    nodes: impl IntoIterator<Item = &'a LayoutNode>,
    edges: impl IntoIterator<Item = &'a LayoutEdge>,
    mut charge: impl FnMut(usize) -> Result<(), E>,
) -> Result<Option<Bounds>, E> {
    let mut bounds = None;
    for node in nodes {
        charge(2)?;
        Bounds::accumulate_points(
            &mut bounds,
            Bounds::from_center(node.x, node.y, node.width, node.height).corner_points(),
        );
    }
    for edge in edges {
        charge(1)?;
        charge(edge.points.len())?;
        Bounds::accumulate_points(
            &mut bounds,
            edge.points.iter().map(|point| (point.x, point.y)),
        );
        if let Some(label) = &edge.label {
            charge(2)?;
            Bounds::accumulate_points(
                &mut bounds,
                Bounds::from_center(label.x, label.y, label.width, label.height).corner_points(),
            );
        }
    }
    Ok(bounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_bounds_preserve_central_label_geometry_and_charge_order() {
        let nodes = [LayoutNode {
            id: "node".into(),
            x: 10.0,
            y: 20.0,
            width: 12.0,
            height: 8.0,
            is_cluster: false,
            label_width: None,
            label_height: None,
        }];
        let edges = [LayoutEdge {
            id: "edge".into(),
            from: "node".into(),
            to: "node".into(),
            from_cluster: None,
            to_cluster: None,
            points: vec![LayoutPoint { x: -5.0, y: 10.0 }],
            label: Some(LayoutLabel {
                x: 20.0,
                y: 35.0,
                width: 6.0,
                height: 4.0,
            }),
            start_label_left: Some(LayoutLabel {
                x: 200.0,
                y: 200.0,
                width: 20.0,
                height: 20.0,
            }),
            start_label_right: None,
            end_label_left: None,
            end_label_right: None,
            start_marker: None,
            end_marker: None,
            stroke_dasharray: None,
        }];
        let expected = Some(Bounds {
            min_x: -5.0,
            min_y: 10.0,
            max_x: 23.0,
            max_y: 37.0,
        });
        assert_eq!(layout_bounds(&nodes, &edges), expected);
        assert_eq!(layout_bounds(&[], &[]), None);

        let mut charges = Vec::new();
        let measured = measure_layout_bounds(&nodes, &edges, |units| {
            charges.push(units);
            Ok::<_, ()>(())
        });
        assert_eq!(measured, Ok(expected));
        assert_eq!(charges, [2, 1, 1, 2]);
    }
}
