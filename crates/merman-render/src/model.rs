#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow",
    feature = "diagram-er",
    feature = "diagram-mindmap"
))]
use serde::Deserialize;
use serde::Serialize;

pub use merman_render_core::{
    Bounds, EdgePaintGeometry, LayoutCluster, LayoutEdge, LayoutLabel, LayoutNode, LayoutPoint,
};

#[cfg(feature = "diagram-class")]
pub use merman_render_graph::class::{
    ClassDiagramLayout, ClassNodeLabelPlan, ClassNodeRowMetrics, ClassPreparedHtmlLabel,
    ClassPreparedHtmlNodeLabels, ClassRenderItem, ClassRenderRoot, ClassRenderRootId,
    ClassRenderTree,
};

/// Versioned container for [`EdgePaintGeometry`].
///
/// Versioned independently of the crate, so consumers can pin a payload shape without pinning a
/// merman release — the same contract `svg-plan-json` establishes for the capability plan.
#[derive(Debug, Clone, Serialize)]
pub struct EdgePaintGeometryOutput {
    schema_version: u32,
    diagram_type: String,
    edges: Vec<EdgePaintGeometry>,
}

impl EdgePaintGeometryOutput {
    /// Bumped whenever the payload shape changes incompatibly.
    pub const SCHEMA_VERSION: u32 = 1;

    pub fn new(diagram_type: String, edges: Vec<EdgePaintGeometry>) -> Self {
        Self {
            schema_version: Self::SCHEMA_VERSION,
            diagram_type,
            edges,
        }
    }

    pub const fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub fn diagram_type(&self) -> &str {
        &self.diagram_type
    }

    pub fn edges(&self) -> &[EdgePaintGeometry] {
        &self.edges
    }

    /// Encodes geometry with exact byte admission and cooperative cancellation.
    ///
    /// Typed geometry construction does not consume this encoded-output budget.
    pub fn write_json_controlled(
        &self,
        writer: &mut impl std::io::Write,
        resources: crate::resources::RenderResourcePolicy,
        control: &merman_model::OperationControl,
    ) -> crate::Result<()> {
        let meter =
            crate::resources::OperationWorkMeter::new_with_control(resources, control.clone());
        let mut output = BoundedJsonWriter {
            writer,
            meter: &meter,
            target: JsonOutput::EdgeGeometry,
            written: 0,
            terminal: None,
        };
        let result = serde_json::to_writer(&mut output, self);
        if let Some(error) = output.terminal {
            return Err(error.into());
        }
        result?;
        meter.checkpoint(merman_model::OperationPhase::Emit)?;
        Ok(())
    }
}

/// Writes a full layout snapshot on the managed, nonrecursive JSON path.
#[doc(hidden)]
pub fn write_layout_snapshot_json(
    snapshot: &merman_model::ManagedJson,
    writer: impl std::io::Write,
    pretty: bool,
    resources: crate::resources::RenderResourcePolicy,
    control: &merman_model::OperationControl,
) -> crate::Result<()> {
    let control = control.for_phase(merman_model::OperationPhase::Emit);
    let meter = crate::resources::OperationWorkMeter::new_with_control(resources, control.clone());
    write_bounded_layout_json(writer, &meter, |output| {
        if pretty {
            snapshot.write_json_pretty_controlled(output, &control)??;
        } else {
            snapshot.write_json_controlled(output, &control)??;
        }
        Ok(())
    })
}

pub(crate) fn write_layout_projection_json(
    layout: &impl Serialize,
    writer: impl std::io::Write,
    meter: &crate::resources::OperationWorkMeter,
    pretty: bool,
) -> crate::Result<()> {
    write_bounded_layout_json(writer, meter, |output| {
        if pretty {
            serde_json::to_writer_pretty(output, layout)?;
        } else {
            serde_json::to_writer(output, layout)?;
        }
        Ok(())
    })
}

fn write_bounded_layout_json(
    mut writer: impl std::io::Write,
    meter: &crate::resources::OperationWorkMeter,
    serialize: impl FnOnce(&mut BoundedJsonWriter<'_, Vec<u8>>) -> crate::Result<()>,
) -> crate::Result<()> {
    let phase = merman_model::OperationPhase::Emit;
    meter.checkpoint(phase)?;
    let mut bytes = Vec::new();
    let mut output = BoundedJsonWriter {
        writer: &mut bytes,
        meter,
        target: JsonOutput::Layout,
        written: 0,
        terminal: None,
    };
    let result = serialize(&mut output);
    if let Some(error) = output.terminal {
        return Err(error.into());
    }
    result?;
    meter.checkpoint(phase)?;
    writer.write_all(&bytes).map_err(serde_json::Error::io)?;
    Ok(())
}

enum JsonOutput {
    EdgeGeometry,
    Layout,
}

struct BoundedJsonWriter<'a, W> {
    writer: &'a mut W,
    meter: &'a crate::resources::OperationWorkMeter,
    target: JsonOutput,
    written: usize,
    terminal: Option<crate::resources::OperationWorkError>,
}

impl<W: std::io::Write> std::io::Write for BoundedJsonWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        for chunk in bytes.chunks(1024) {
            let admitted = match self.target {
                JsonOutput::Layout => self
                    .meter
                    .preflight_layout_json_bytes(self.written, chunk.len()),
                JsonOutput::EdgeGeometry => self
                    .meter
                    .preflight_geometry_json_bytes(self.written, chunk.len()),
            };
            if let Err(error) = admitted {
                self.terminal = Some(error);
                return Err(std::io::Error::other("JSON output terminated"));
            }
            self.writer.write_all(chunk)?;
            self.written += chunk.len();
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush()
    }
}

#[cfg(feature = "diagram-block")]
pub use merman_render_structured::block::BlockDiagramLayout;

#[cfg(feature = "diagram-requirement")]
pub use merman_render_graph::requirement::RequirementDiagramLayout;

#[cfg(feature = "diagram-architecture")]
pub use merman_render_graph::architecture::{
    ArchitectureCompoundBounds, ArchitectureCytoscapeServiceBounds,
    ArchitectureCytoscapeServiceLabelMetrics, ArchitectureDiagramLayout,
};

#[cfg(feature = "diagram-mindmap")]
pub use merman_render_graph::mindmap::MindmapDiagramLayout;

#[cfg(feature = "diagram-sankey")]
pub use merman_render_charts::sankey::{SankeyDiagramLayout, SankeyLinkLayout, SankeyNodeLayout};

#[cfg(feature = "diagram-radar")]
pub use merman_render_charts::radar::{
    RadarAxisLayout, RadarCurveLayout, RadarDiagramLayout, RadarGraticuleShapeLayout,
    RadarLegendItemLayout,
};

#[cfg(feature = "diagram-treemap")]
pub use merman_render_charts::treemap::{
    TreemapDiagramLayout, TreemapLeafLayout, TreemapSectionLayout,
};

#[cfg(feature = "diagram-venn")]
pub use merman_render_charts::venn::{
    VennAreaLayout, VennCircleLayout, VennDiagramLayout, VennTextAreaLayout,
    VennTextDebugCellLayout, VennTextNodeLayout,
};

#[cfg(feature = "diagram-xychart")]
pub use merman_render_charts::xychart::{
    XyChartDiagramLayout, XyChartDrawableElem, XyChartPathData, XyChartRectData, XyChartTextData,
};

#[cfg(feature = "diagram-quadrant-chart")]
pub use merman_render_charts::quadrantchart::{
    QuadrantChartAxisLabelData, QuadrantChartBorderLineData, QuadrantChartDiagramLayout,
    QuadrantChartPointData, QuadrantChartQuadrantData, QuadrantChartTextData,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
pub struct FlowchartLayout {
    pub nodes: Vec<LayoutNode>,
    #[serde(
        default,
        rename = "shapeGeometries",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub shape_geometries: Vec<merman_render_flow::shape_geometry::FlowchartShapeGeometry>,
    pub edges: Vec<LayoutEdge>,
    /// Render-only occurrence ownership for `edges`.
    ///
    /// The typed sidecar is intentionally crate-private: compatibility JSON exposes Mermaid's raw
    /// edge id, while render internals bind geometry to the semantic occurrence key.
    #[serde(skip)]
    pub(crate) edge_owners: crate::flowchart::FlowchartEdgeOwners,
    pub clusters: Vec<LayoutCluster>,
    pub bounds: Option<Bounds>,
    /// Mermaid's DOM insertion order for each extracted root graph (`""` = top-level root).
    #[serde(skip)]
    pub dom_node_order_by_root: std::collections::HashMap<String, Vec<String>>,
    /// Retained for callers that inspect the Mermaid 12 DOM mode independently of layout geometry.
    #[serde(skip)]
    pub uses_elk_adapter_dom: bool,
    #[serde(skip)]
    pub(crate) route_contract: crate::graph_layout::RouteContract,
    #[serde(skip)]
    pub(crate) placement: crate::layout_frame::GraphPlacement,
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow",
    feature = "diagram-er",
    feature = "diagram-mindmap"
))]
pub use merman_render_core::{
    SwimlaneDirection, SwimlaneEdgeLayout, SwimlaneLaneLayout, SwimlaneNodeLayout,
    SwimlaneTitleRect,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow",
    feature = "diagram-er",
    feature = "diagram-mindmap"
))]
pub struct SwimlaneLayout {
    pub direction: SwimlaneDirection,
    pub nodes: Vec<SwimlaneNodeLayout>,
    pub lanes: Vec<SwimlaneLaneLayout>,
    pub edges: Vec<SwimlaneEdgeLayout>,
    /// Render-only semantic occurrence ownership aligned with `edges`.
    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
    #[serde(skip)]
    pub(crate) edge_owners: crate::flowchart::FlowchartEdgeOwners,
    #[cfg(all(
        feature = "layout-shoal",
        any(feature = "diagram-flowchart", feature = "diagram-swimlane")
    ))]
    #[serde(skip)]
    pub(crate) shoal: Option<crate::swimlane::SwimlaneShoal>,
    pub bounds: Option<Bounds>,
}

#[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
impl SwimlaneLayout {
    pub(crate) const fn has_canonical_routes(&self) -> bool {
        #[cfg(feature = "layout-shoal")]
        return self.shoal.is_some();
        #[cfg(not(feature = "layout-shoal"))]
        false
    }
}

#[cfg(feature = "diagram-state")]
pub use merman_render_graph::state::StateDiagramLayout;

#[cfg(feature = "diagram-er")]
pub use merman_render_graph::er::ErDiagramLayout;

#[cfg(feature = "diagram-sequence")]
pub use merman_render_sequence::frame::{SequenceFrameLayout, SequenceFrameSectionLayout};

#[cfg(feature = "diagram-sequence")]
pub use merman_render_sequence::model::{
    SequenceActivationLayout, SequenceDiagramLayout, SequenceParticipantBoxLayout,
    SequenceTextLayout,
};

#[cfg(feature = "diagram-info")]
pub use merman_render_structured::info::InfoDiagramLayout;

#[cfg(feature = "diagram-packet")]
pub use merman_render_structured::packet::{
    PacketBlockLayout, PacketDiagramLayout, PacketWordLayout,
};

#[cfg(feature = "diagram-pie")]
pub use merman_render_charts::pie::{PieDiagramLayout, PieLegendItemLayout, PieSliceLayout};

#[cfg(feature = "diagram-timeline")]
pub use merman_render_structured::timeline::{
    TimelineDiagramLayout, TimelineLineLayout, TimelineNodeLayout, TimelineSectionLayout,
    TimelineTaskLayout,
};

#[cfg(feature = "diagram-journey")]
pub use merman_render_structured::journey::{
    JourneyActorLegendItemLayout, JourneyActorLegendLineLayout, JourneyDiagramLayout,
    JourneyLineLayout, JourneyMouthKind, JourneySectionLayout, JourneyTaskActorCircleLayout,
    JourneyTaskLayout,
};

#[cfg(feature = "diagram-kanban")]
pub use merman_render_structured::kanban::{
    KanbanDiagramLayout, KanbanItemLayout, KanbanSectionLayout,
};

#[cfg(feature = "diagram-git-graph")]
pub use merman_render_graph::gitgraph::{
    GitGraphArrowLayout, GitGraphBranchLayout, GitGraphCommitLayout, GitGraphDiagramLayout,
};

#[cfg(feature = "diagram-tree-view")]
pub use merman_render_structured::tree_view::{
    TreeViewDiagramLayout, TreeViewLineLayout, TreeViewNodeLayout,
};

#[cfg(feature = "diagram-ishikawa")]
pub use merman_render_structured::ishikawa::{
    IshikawaBranchLayout, IshikawaCauseLabelGroupLayout, IshikawaDiagramLayout, IshikawaHeadLayout,
    IshikawaLabelBoxLayout, IshikawaLineLayout, IshikawaPairLayout, IshikawaSubGroupLayout,
    IshikawaTextLayout,
};

#[cfg(feature = "diagram-event-modeling")]
pub use merman_render_structured::eventmodeling::{
    EventModelingBoxLayout, EventModelingDiagramLayout, EventModelingRelationLayout,
    EventModelingSwimlaneLayout,
};

#[cfg(feature = "diagram-cynefin")]
pub use merman_render_structured::cynefin::{
    CynefinDiagramLayout, CynefinDomainLayout, CynefinItemLayout, CynefinTransitionLayout,
};

#[cfg(feature = "diagram-railroad")]
pub use merman_render_structured::railroad::{
    RailroadDiagramLayout, RailroadElementLayout, RailroadPathLayout, RailroadRuleLayout,
};

#[cfg(feature = "diagram-gantt")]
pub use merman_render_structured::gantt::{
    GanttAxisTickLayout, GanttDiagramLayout, GanttExcludeRangeLayout, GanttRowLayout,
    GanttSectionTitleLayout, GanttTaskBarLayout, GanttTaskLabelLayout, GanttTaskLayout,
};

#[cfg(feature = "diagram-c4")]
pub use merman_render_graph::c4::{
    C4BoundaryLayout, C4DiagramLayout, C4ImageLayout, C4RelLayout, C4ShapeLayout, C4TextBlockLayout,
};

pub use merman_render_core::error_diagram::ErrorDiagramLayout;

#[cfg(test)]
mod layout_json_tests {
    use super::write_layout_snapshot_json;
    use crate::resources::{RenderResourcePolicy, ResourceLimitId};
    use merman_model::{
        CancelReason, ManagedJson, OperationCancelled, OperationControl, OperationPhase,
    };
    use serde_json::Value;

    #[test]
    fn layout_json_observes_cancellation_during_managed_serialization() {
        let snapshot = ManagedJson::from_value(
            (0..160).fold(Value::Null, |child, _| Value::Array(vec![child])),
        );
        for pretty in [false, true] {
            let control = OperationControl::new();
            control.cancel_after_checkpoints(16);
            let mut bytes = Vec::new();
            let error = write_layout_snapshot_json(
                &snapshot,
                &mut bytes,
                pretty,
                RenderResourcePolicy::unbounded_for_trusted_input(),
                &control,
            )
            .unwrap_err();
            assert!(matches!(
                error,
                crate::Error::Cancelled(OperationCancelled {
                    phase: OperationPhase::Emit,
                    reason: CancelReason::Requested,
                })
            ));
            assert!(bytes.is_empty());
        }
    }

    #[test]
    fn layout_snapshot_json_admits_only_complete_documents_in_the_selected_format() {
        let snapshot = ManagedJson::from_value(serde_json::json!({"nodes": ["A", "B"]}));
        for pretty in [false, true] {
            let expected = if pretty {
                serde_json::to_vec_pretty(&*snapshot)
            } else {
                serde_json::to_vec(&*snapshot)
            }
            .unwrap();
            for limit in [expected.len() - 1, expected.len()] {
                let resources = RenderResourcePolicy::default()
                    .with_limit(ResourceLimitId::MaxLayoutJsonBytes, limit)
                    .unwrap();
                let mut bytes = Vec::new();
                let result = write_layout_snapshot_json(
                    &snapshot,
                    &mut bytes,
                    pretty,
                    resources,
                    &OperationControl::new(),
                );
                if limit == expected.len() {
                    result.unwrap();
                    assert_eq!(bytes, expected);
                } else {
                    let crate::Error::ResourceLimitExceeded(details) = result.unwrap_err() else {
                        panic!("expected a layout JSON resource error");
                    };
                    assert_eq!(details.limit, "max_layout_json_bytes");
                    assert_eq!(details.actual, expected.len());
                    assert_eq!(details.max, limit);
                    assert!(bytes.is_empty());
                }
            }
        }
    }
}
