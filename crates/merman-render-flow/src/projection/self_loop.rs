use super::FlowEdge;
use merman_model::families::flowchart::FlowEdgeMarker;

pub fn flowchart_dagre_merges_self_loop_segments(keyword: &str) -> bool {
    // Mermaid 12.2 dagre/index.js excludes Agentflow from its fixed diagram-type allowlist.
    // The other callers of this Flowchart projection retain their existing Flowchart policy.
    keyword != "agentflow-beta"
}

pub struct FlowchartSelfLoopHelperEdges {
    #[cfg(feature = "layout-dagre")]
    pub special_id_1: String,
    #[cfg(feature = "layout-dagre")]
    pub special_id_2: String,
    pub edge1: FlowEdge,
    pub edge_mid: FlowEdge,
    pub edge2: FlowEdge,
}

struct FlowchartSelfLoopEdgeSpec {
    id: String,
    from: String,
    to: String,
    label: Option<merman_model::families::flowchart::render_graph::RenderText>,
    label_type: Option<merman_model::families::flowchart::render_graph::RenderText>,
    edge_type: Option<merman_model::families::flowchart::render_graph::RenderText>,
    start_marker: FlowEdgeMarker,
    end_marker: FlowEdgeMarker,
}

pub fn flowchart_self_loop_helper_edges(base: &FlowEdge) -> FlowchartSelfLoopHelperEdges {
    let node_id = base.from.as_str();
    let special_id_1 = format!("{node_id}---{node_id}---1");
    let special_id_2 = format!("{node_id}---{node_id}---2");
    let endpoint_label = Some(String::new().into());

    let edge1 = flowchart_self_loop_edge_from_base(
        base,
        FlowchartSelfLoopEdgeSpec {
            id: format!("{node_id}-cyclic-special-1"),
            from: node_id.to_string(),
            to: special_id_1.clone(),
            label: endpoint_label.clone(),
            label_type: None,
            edge_type: Some("arrow_open".into()),
            start_marker: base.start_marker,
            end_marker: FlowEdgeMarker::None,
        },
    );
    let edge_mid = flowchart_self_loop_edge_from_base(
        base,
        FlowchartSelfLoopEdgeSpec {
            id: format!("{node_id}-cyclic-special-mid"),
            from: special_id_1.clone(),
            to: special_id_2.clone(),
            label: base.label.clone(),
            label_type: base.label_type.clone(),
            edge_type: Some("arrow_open".into()),
            start_marker: FlowEdgeMarker::None,
            end_marker: FlowEdgeMarker::None,
        },
    );
    let edge2 = flowchart_self_loop_edge_from_base(
        base,
        FlowchartSelfLoopEdgeSpec {
            id: format!("{node_id}-cyclic-special-2"),
            from: special_id_2.clone(),
            to: node_id.to_string(),
            label: endpoint_label,
            label_type: base.label_type.clone(),
            edge_type: base.edge_type.clone(),
            start_marker: FlowEdgeMarker::None,
            end_marker: base.end_marker,
        },
    );

    FlowchartSelfLoopHelperEdges {
        #[cfg(feature = "layout-dagre")]
        special_id_1,
        #[cfg(feature = "layout-dagre")]
        special_id_2,
        edge1,
        edge_mid,
        edge2,
    }
}

fn flowchart_self_loop_edge_from_base(
    base: &FlowEdge,
    spec: FlowchartSelfLoopEdgeSpec,
) -> FlowEdge {
    FlowEdge {
        id: spec.id.into(),
        from: spec.from.into(),
        to: spec.to.into(),
        label: spec.label,
        label_type: spec.label_type,
        edge_type: spec.edge_type,
        arrow: base.arrow.clone(),
        start_marker: spec.start_marker,
        end_marker: spec.end_marker,
        is_user_defined_id: false,
        stroke: base.stroke.clone(),
        stroke_kind: base.stroke_kind,
        visibility: base.visibility,
        interpolate: base.interpolate.clone(),
        classes: base.classes.clone(),
        style: base.style.clone(),
        animate: base.animate,
        animation: base.animation.clone(),
        step: base.step,
        length: base.length,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merman_model::families::flowchart::{FlowEdgeStroke, FlowEdgeVisibility};

    fn self_loop(start_marker: FlowEdgeMarker, end_marker: FlowEdgeMarker) -> FlowEdge {
        FlowEdge {
            id: "L_A_A_0".into(),
            from: "A".into(),
            to: "A".into(),
            label: Some("loop".into()),
            label_type: Some("text".into()),
            edge_type: Some("arrow_cross".into()),
            arrow: "o--x".into(),
            start_marker,
            end_marker,
            is_user_defined_id: false,
            stroke: Some("normal".into()),
            stroke_kind: FlowEdgeStroke::Normal,
            visibility: FlowEdgeVisibility::Visible,
            interpolate: None,
            classes: Vec::new(),
            style: Vec::new(),
            animate: None,
            animation: None,
            step: None,
            length: 1,
        }
    }

    #[test]
    fn self_loop_helpers_preserve_step_metadata() {
        for step in [None, Some(3.0)] {
            let mut base = self_loop(FlowEdgeMarker::Circle, FlowEdgeMarker::Cross);
            base.step = step;
            let helpers = flowchart_self_loop_helper_edges(&base);
            for edge in [&helpers.edge1, &helpers.edge_mid, &helpers.edge2] {
                assert_eq!(edge.step, step);
            }
        }
    }

    #[test]
    fn self_loop_helpers_keep_endpoint_markers_on_the_outer_segments_only() {
        for (start_marker, end_marker) in [
            (FlowEdgeMarker::Circle, FlowEdgeMarker::Cross),
            (FlowEdgeMarker::Point, FlowEdgeMarker::Point),
        ] {
            let helpers = flowchart_self_loop_helper_edges(&self_loop(start_marker, end_marker));

            assert_eq!(helpers.edge1.start_marker, start_marker);
            assert_eq!(helpers.edge1.end_marker, FlowEdgeMarker::None);
            assert_eq!(helpers.edge_mid.start_marker, FlowEdgeMarker::None);
            assert_eq!(helpers.edge_mid.end_marker, FlowEdgeMarker::None);
            assert_eq!(helpers.edge2.start_marker, FlowEdgeMarker::None);
            assert_eq!(helpers.edge2.end_marker, end_marker);
        }
    }
}
