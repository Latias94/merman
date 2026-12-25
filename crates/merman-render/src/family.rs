mod capability;
pub(crate) mod native_typography;
mod preparation;

#[doc(hidden)]
pub use capability::parsed_render_requires_math;
pub use capability::{RenderCapabilityPlan, plan_render, supports_diagram_type};
pub use capability::{has_edge_geometry, plan_render_with_options, validate_layout_options};

use crate::environment::{RenderSession, RenderSessionReport};
use crate::math::PreparedMathEvidenceLease;
use crate::model::*;
use crate::resources::ResourceLimitPhase;
use crate::svg::{
    FlowchartEdgeTraceCollector, ResvgCompatibleSvg, StandaloneSvgArtifact, SvgDebugOptions,
    SvgOutputProfile, SvgPipeline, SvgPipelinePreset, SvgPostprocessExecution,
    SvgPostprocessMetadata, SvgRenderOptions,
};
use crate::theme::ThemePortabilityRequirement;
#[cfg(feature = "diagram-wardley")]
use crate::wardley::WardleyDiagramLayout;
use crate::{Error, LayoutExecution, LayoutOptions, RenderCapability, Result};
use merman_model::ManagedJson;
use merman_model::OperationPhase;
use merman_model::families as diagrams;
#[cfg(feature = "diagram-class")]
use merman_model::families::class::ClassDiagram;
use merman_model::family::DiagramFamilyId;
use merman_model::presentation::PresentationContext;
use merman_model::presentation::{
    BuiltinRenderSemantic, PresentationDiagram, PresentationMetadata, RenderSemanticModel,
};
#[doc(hidden)]
pub use merman_render_core::layout_backend::GraphLayoutBackend;
use std::sync::Arc;

#[doc(hidden)]
pub fn validate_svg_output_profile(
    profile: SvgOutputProfile,
    family: Option<DiagramFamilyId>,
    pipeline: Option<&SvgPipeline>,
) -> Result<()> {
    if profile == SvgOutputProfile::MermaidV12Parity {
        return Ok(());
    }
    if let Some(pipeline) = pipeline {
        pipeline.validate_output_profile(profile, family)?;
    }
    let sequence = cfg!(feature = "diagram-sequence") && family == Some(DiagramFamilyId::SEQUENCE);
    let flowchart = cfg!(all(
        feature = "diagram-flowchart",
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal-flat"
        )
    )) && family == Some(DiagramFamilyId::FLOWCHART);
    let agentflow = cfg!(all(
        feature = "diagram-agentflow",
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal-flat"
        )
    )) && family == Some(DiagramFamilyId::AGENTFLOW);
    let graph_layout = cfg!(any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal-flat",
        feature = "layout-grid",
        feature = "layout-layered"
    ));
    let class = cfg!(feature = "diagram-class") && family == Some(DiagramFamilyId::CLASS);
    let state = cfg!(feature = "diagram-state") && family == Some(DiagramFamilyId::STATE);
    let er = cfg!(feature = "diagram-er") && family == Some(DiagramFamilyId::ER);
    let kanban = cfg!(feature = "diagram-kanban") && family == Some(DiagramFamilyId::KANBAN);
    let packet = cfg!(feature = "diagram-packet") && family == Some(DiagramFamilyId::PACKET);
    let quadrant =
        cfg!(feature = "diagram-quadrant-chart") && family == Some(DiagramFamilyId::QUADRANT_CHART);
    let xy = cfg!(feature = "diagram-xychart") && family == Some(DiagramFamilyId::XY_CHART);
    let pie = cfg!(feature = "diagram-pie") && family == Some(DiagramFamilyId::PIE);
    let radar = cfg!(feature = "diagram-radar") && family == Some(DiagramFamilyId::RADAR);
    let railroad = cfg!(feature = "diagram-railroad") && family == Some(DiagramFamilyId::RAILROAD);
    let tree_view =
        cfg!(feature = "diagram-tree-view") && family == Some(DiagramFamilyId::TREE_VIEW);
    let treemap = cfg!(feature = "diagram-treemap") && family == Some(DiagramFamilyId::TREEMAP);
    let gantt = cfg!(feature = "diagram-gantt") && family == Some(DiagramFamilyId::GANTT);
    let timeline = cfg!(feature = "diagram-timeline") && family == Some(DiagramFamilyId::TIMELINE);
    let git_graph =
        cfg!(feature = "diagram-git-graph") && family == Some(DiagramFamilyId::GIT_GRAPH);
    let journey = cfg!(feature = "diagram-journey") && family == Some(DiagramFamilyId::JOURNEY);
    let c4 = cfg!(feature = "diagram-c4") && family == Some(DiagramFamilyId::C4);
    let swimlane = cfg!(feature = "diagram-swimlane") && family == Some(DiagramFamilyId::SWIMLANE);
    let block = cfg!(feature = "diagram-block") && family == Some(DiagramFamilyId::BLOCK);
    let mindmap = cfg!(feature = "diagram-mindmap") && family == Some(DiagramFamilyId::MINDMAP);
    let architecture = cfg!(all(
        feature = "diagram-architecture",
        feature = "layout-shoal-flat"
    )) && family == Some(DiagramFamilyId::ARCHITECTURE);
    let requirement =
        cfg!(feature = "diagram-requirement") && family == Some(DiagramFamilyId::REQUIREMENT);
    let usecase = cfg!(feature = "diagram-usecase") && family == Some(DiagramFamilyId::USECASE);
    let json = cfg!(feature = "diagram-json") && family == Some(DiagramFamilyId::JSON);
    let info = cfg!(feature = "diagram-info") && family == Some(DiagramFamilyId::INFO);
    let cynefin = cfg!(feature = "diagram-cynefin") && family == Some(DiagramFamilyId::CYNEFIN);
    let event_modeling =
        cfg!(feature = "diagram-event-modeling") && family == Some(DiagramFamilyId::EVENT_MODELING);
    let ishikawa = cfg!(feature = "diagram-ishikawa") && family == Some(DiagramFamilyId::ISHIKAWA);
    let sankey = cfg!(feature = "diagram-sankey") && family == Some(DiagramFamilyId::SANKEY);
    let wardley = cfg!(feature = "diagram-wardley") && family == Some(DiagramFamilyId::WARDLEY);
    let venn = cfg!(feature = "diagram-venn") && family == Some(DiagramFamilyId::VENN);
    let zenuml = cfg!(feature = "diagram-zenuml") && family == Some(DiagramFamilyId::ZENUML);
    if cfg!(feature = "native-compact")
        && (sequence
            || flowchart
            || agentflow
            || swimlane
            || (graph_layout && (class || state || er || requirement || usecase))
            || block
            || mindmap
            || architecture
            || json
            || info
            || cynefin
            || event_modeling
            || ishikawa
            || sankey
            || wardley
            || venn
            || zenuml
            || kanban
            || packet
            || quadrant
            || xy
            || pie
            || radar
            || railroad
            || tree_view
            || treemap
            || gantt
            || timeline
            || git_graph
            || journey
            || c4)
    {
        Ok(())
    } else {
        Err(compact_family_unavailable())
    }
}

/// Auto requires a preparation that both producers can consume. Compact math currently retains
/// vector-only label artifacts, so math-bearing diagrams use the ordinary parity preparation.
#[doc(hidden)]
pub fn validate_auto_svg_output_profile(
    parsed: &PresentationDiagram,
    pipeline: Option<&SvgPipeline>,
) -> Result<()> {
    validate_svg_output_profile(
        SvgOutputProfile::NativeCompact,
        parsed.family_id(),
        pipeline,
    )?;
    if capability::parsed_render_requires_math(parsed) {
        return Err(Error::UnsupportedSvgOutputProfile {
            profile: SvgOutputProfile::NativeCompact,
            reason: "automatic producer selection requires shared math preparation",
        });
    }
    Ok(())
}

/// Resolves the effective graph loader using the same family admission as preparation.
#[doc(hidden)]
pub fn resolve_layout_backend(
    family: DiagramFamilyId,
    diagram_type: &str,
    config: &merman_model::presentation::PresentationConfig,
) -> Result<GraphLayoutBackend> {
    crate::layout_backend::resolve(family, diagram_type, config)
}

/// Whether the family accepts the Shoal loader when it is available.
#[doc(hidden)]
pub fn supports_shoal_layout(family: DiagramFamilyId, diagram_type: &str) -> bool {
    crate::layout_backend::supports_shoal(family, diagram_type)
}

pub(crate) fn compact_family_unavailable() -> Error {
    Error::UnsupportedSvgOutputProfile {
        profile: SvgOutputProfile::NativeCompact,
        reason: "a compact renderer is not enabled for this diagram family",
    }
}

#[cfg(any(
    feature = "diagram-packet",
    all(feature = "diagram-mindmap", feature = "layout-shoal")
))]
fn native_canvas_padding(session: &RenderSession) -> f64 {
    session
        .native_theme()
        .map_or(0.0, |theme| theme.resolved().canvas().padding_px)
}

/// Borrowed paint vocabulary for terminal exporters of admitted compact scenes.
#[cfg(feature = "native-compact")]
#[doc(hidden)]
pub mod compact_paint {
    pub use merman_render_core::number_format::canonicalize_number;
    pub use merman_render_core::paint_scene::*;
}

#[cfg(feature = "native-compact")]
#[doc(hidden)]
pub type CompactExportCompletion<T> = FamilyRenderCompletion<(T, Vec<RenderCapability>)>;

/// Stable identity for a built-in typed render family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RenderFamilyKind {
    Error,
    Mindmap,
    State,
    Sequence,
    Zenuml,
    Flowchart,
    Swimlane,
    Architecture,
    Class,
    C4,
    Cynefin,
    Wardley,
    Railroad,
    Kanban,
    Gantt,
    Pie,
    Packet,
    Timeline,
    Journey,
    Requirement,
    Sankey,
    Radar,
    Info,
    Treemap,
    Block,
    Er,
    QuadrantChart,
    XyChart,
    GitGraph,
    TreeView,
    Json,
    Ishikawa,
    EventModeling,
    Venn,
    Usecase,
    Agentflow,
}

impl RenderFamilyKind {
    fn from_family_id(family_id: DiagramFamilyId) -> Self {
        match family_id {
            DiagramFamilyId::MINDMAP => RenderFamilyKind::Mindmap,
            DiagramFamilyId::STATE => RenderFamilyKind::State,
            DiagramFamilyId::SEQUENCE => RenderFamilyKind::Sequence,
            DiagramFamilyId::ZENUML => RenderFamilyKind::Zenuml,
            DiagramFamilyId::FLOWCHART => RenderFamilyKind::Flowchart,
            DiagramFamilyId::SWIMLANE => RenderFamilyKind::Swimlane,
            DiagramFamilyId::ARCHITECTURE => RenderFamilyKind::Architecture,
            DiagramFamilyId::CLASS => RenderFamilyKind::Class,
            DiagramFamilyId::C4 => RenderFamilyKind::C4,
            DiagramFamilyId::CYNEFIN => RenderFamilyKind::Cynefin,
            DiagramFamilyId::WARDLEY => RenderFamilyKind::Wardley,
            DiagramFamilyId::RAILROAD => RenderFamilyKind::Railroad,
            DiagramFamilyId::KANBAN => RenderFamilyKind::Kanban,
            DiagramFamilyId::GANTT => RenderFamilyKind::Gantt,
            DiagramFamilyId::PIE => RenderFamilyKind::Pie,
            DiagramFamilyId::PACKET => RenderFamilyKind::Packet,
            DiagramFamilyId::TIMELINE => RenderFamilyKind::Timeline,
            DiagramFamilyId::JOURNEY => RenderFamilyKind::Journey,
            DiagramFamilyId::REQUIREMENT => RenderFamilyKind::Requirement,
            DiagramFamilyId::SANKEY => RenderFamilyKind::Sankey,
            DiagramFamilyId::RADAR => RenderFamilyKind::Radar,
            DiagramFamilyId::INFO => RenderFamilyKind::Info,
            DiagramFamilyId::TREEMAP => RenderFamilyKind::Treemap,
            DiagramFamilyId::BLOCK => RenderFamilyKind::Block,
            DiagramFamilyId::ER => RenderFamilyKind::Er,
            DiagramFamilyId::QUADRANT_CHART => RenderFamilyKind::QuadrantChart,
            DiagramFamilyId::XY_CHART => RenderFamilyKind::XyChart,
            DiagramFamilyId::GIT_GRAPH => RenderFamilyKind::GitGraph,
            DiagramFamilyId::TREE_VIEW => RenderFamilyKind::TreeView,
            DiagramFamilyId::JSON => RenderFamilyKind::Json,
            DiagramFamilyId::ISHIKAWA => RenderFamilyKind::Ishikawa,
            DiagramFamilyId::EVENT_MODELING => RenderFamilyKind::EventModeling,
            DiagramFamilyId::VENN => RenderFamilyKind::Venn,
            DiagramFamilyId::USECASE => RenderFamilyKind::Usecase,
            DiagramFamilyId::AGENTFLOW => RenderFamilyKind::Agentflow,
            DiagramFamilyId::ERROR => RenderFamilyKind::Error,
            _ => unreachable!("built-in artifact has a built-in family identity"),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Mindmap => "mindmap",
            Self::State => "state",
            Self::Sequence => "sequence",
            Self::Zenuml => "zenuml",
            Self::Flowchart => "flowchart",
            Self::Swimlane => "swimlane",
            Self::Architecture => "architecture",
            Self::Class => "class",
            Self::C4 => "c4",
            Self::Cynefin => "cynefin",
            Self::Wardley => "wardley",
            Self::Railroad => "railroad",
            Self::Kanban => "kanban",
            Self::Gantt => "gantt",
            Self::Pie => "pie",
            Self::Packet => "packet",
            Self::Timeline => "timeline",
            Self::Journey => "journey",
            Self::Requirement => "requirement",
            Self::Sankey => "sankey",
            Self::Radar => "radar",
            Self::Info => "info",
            Self::Treemap => "treemap",
            Self::Block => "block",
            Self::Er => "er",
            Self::QuadrantChart => "quadrantChart",
            Self::XyChart => "xychart",
            Self::GitGraph => "gitGraph",
            Self::TreeView => "treeView",
            Self::Json => "json",
            Self::Ishikawa => "ishikawa",
            Self::EventModeling => "eventmodeling",
            Self::Venn => "venn",
            Self::Usecase => "usecase",
            Self::Agentflow => "agentflow",
        }
    }
}

impl std::fmt::Display for RenderFamilyKind {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// Family identity and operation report frozen after SVG work completes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FamilyRenderReport {
    family_id: DiagramFamilyId,
    session: RenderSessionReport,
    output_mutated: bool,
}

impl FamilyRenderReport {
    fn freeze(family_id: DiagramFamilyId, session: RenderSession, output_mutated: bool) -> Self {
        Self {
            family_id,
            session: session.report(),
            output_mutated,
        }
    }

    pub fn family_kind(&self) -> RenderFamilyKind {
        RenderFamilyKind::from_family_id(self.family_id)
    }

    pub const fn family_id(&self) -> DiagramFamilyId {
        self.family_id
    }

    /// Whether document CSS or a custom postprocessor changed the generated output.
    pub const fn output_mutated(&self) -> bool {
        self.output_mutated
    }

    pub const fn session_report(&self) -> &RenderSessionReport {
        &self.session
    }

    pub fn into_session_report(self) -> RenderSessionReport {
        self.session
    }
}

struct FamilyRenderContext {
    layout_backend: GraphLayoutBackend,
    family_id: DiagramFamilyId,
    session: RenderSession,
    projected_metadata: Option<Box<PresentationMetadata>>,
    native_metadata: Option<Box<PresentationMetadata>>,
    fit_width: Option<f64>,
}

#[derive(Clone, Copy)]
pub(crate) struct FamilyExecutionView<'a> {
    layout_backend: GraphLayoutBackend,
    family_id: DiagramFamilyId,
    session: &'a RenderSession,
    fit_width: Option<f64>,
}

impl<'a> FamilyExecutionView<'a> {
    pub(crate) const fn family_id(self) -> DiagramFamilyId {
        self.family_id
    }

    pub(crate) const fn layout_backend(self) -> GraphLayoutBackend {
        self.layout_backend
    }

    pub(crate) const fn session(self) -> &'a RenderSession {
        self.session
    }

    pub(crate) const fn fit_width(self) -> Option<f64> {
        self.fit_width
    }

    pub(crate) fn native_theme(self) -> Option<&'a crate::theme::FamilyTheme> {
        self.session
            .native_theme()
            .map(|theme| theme.resolved().family(self.family_id.as_str()))
    }

    #[cfg(test)]
    pub(crate) const fn for_test(
        session: &'a RenderSession,
        family_id: DiagramFamilyId,
        layout_backend: GraphLayoutBackend,
    ) -> Self {
        Self {
            layout_backend,
            family_id,
            session,
            fit_width: None,
        }
    }
}

impl FamilyRenderContext {
    const fn resolve(
        session: RenderSession,
        family_id: DiagramFamilyId,
        layout_backend: GraphLayoutBackend,
    ) -> Self {
        Self {
            layout_backend,
            family_id,
            session,
            projected_metadata: None,
            native_metadata: None,
            fit_width: None,
        }
    }

    fn render_metadata<'a>(&'a self, parsed: &'a PresentationMetadata) -> &'a PresentationMetadata {
        self.native_metadata
            .as_deref()
            .unwrap_or_else(|| self.projected_metadata.as_deref().unwrap_or(parsed))
    }

    const fn family_id(&self) -> DiagramFamilyId {
        self.family_id
    }

    const fn session(&self) -> &RenderSession {
        &self.session
    }

    const fn execution(&self) -> FamilyExecutionView<'_> {
        FamilyExecutionView {
            layout_backend: self.layout_backend,
            family_id: self.family_id,
            session: &self.session,
            fit_width: self.fit_width,
        }
    }
}

#[derive(Debug)]
pub(crate) struct FamilyPair<S, L> {
    semantic: S,
    layout: L,
}

impl<S: std::ops::Deref, L> FamilyPair<S, L> {
    fn new(semantic: S, layout: L) -> Self {
        Self { semantic, layout }
    }

    #[allow(dead_code, reason = "Used by enabled family renderers.")]
    pub(crate) fn semantic(&self) -> &S::Target {
        &self.semantic
    }

    pub(crate) fn layout(&self) -> &L {
        &self.layout
    }
}

impl<S: std::ops::Deref, L> FamilyPair<S, L>
where
    S::Target: BuiltinRenderSemantic,
{
    fn compatibility_json(
        &self,
        metadata: &PresentationMetadata,
        output_context: &PresentationContext,
        control: &merman_model::OperationControl,
    ) -> Result<ManagedJson> {
        self.semantic
            .compatibility_json_with_context_controlled(metadata, output_context, control)?
            .map_err(Error::SemanticProjection)
    }
}

#[derive(Debug)]
#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
pub(crate) struct FlowchartFamilyArtifact<'parsed, L> {
    pair: FamilyPair<std::borrow::Cow<'parsed, diagrams::flowchart::render_graph::RenderGraph>, L>,
    render_context: std::borrow::Cow<'parsed, diagrams::flowchart::FlowchartRenderContext>,
    paint: merman_render_flow::preparation::FlowchartPreparedPaint,
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
impl<'parsed, L> FlowchartFamilyArtifact<'parsed, L> {
    pub(crate) fn pair(
        &self,
    ) -> &FamilyPair<std::borrow::Cow<'parsed, diagrams::flowchart::render_graph::RenderGraph>, L>
    {
        &self.pair
    }

    pub(crate) fn render_context(&self) -> &diagrams::flowchart::FlowchartRenderContext {
        &self.render_context
    }

    pub(crate) fn svg_request<'a>(
        &'a self,
        metadata: &'a PresentationMetadata,
        layout: merman_render_flow::svg::FlowchartSvgLayout<'a>,
        swimlane_layout: Option<merman_render_flow::svg::SwimlaneSvgLayout<'a>>,
    ) -> Result<merman_render_flow::svg::FlowchartSvgModelRequest<'a>> {
        self.paint.svg_request(
            crate::flowchart::FlowchartRenderModelRef::new(
                self.pair.semantic(),
                self.render_context(),
            ),
            metadata,
            layout,
            swimlane_layout,
        )
    }

    #[cfg(all(test, feature = "all-diagrams"))]
    fn svg_label_sidecar(&self) -> &crate::flowchart::FlowchartSvgLabelSidecar {
        self.paint.svg_label_sidecar()
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-class")]
pub(crate) struct ClassFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed ClassDiagram, ClassDiagramLayout>,
    routes: crate::class::ClassRoutes,
    render_plan: merman_render_graph::class::ClassRenderPlan,
}

#[derive(Debug)]
#[cfg(feature = "diagram-c4")]
pub(crate) struct C4FamilyArtifact<'parsed> {
    pair: FamilyPair<
        &'parsed diagrams::c4::C4DiagramModel,
        merman_render_graph::c4::C4PreparedArtifact,
    >,
    #[cfg(feature = "layout-shoal-flat")]
    shoal: Option<crate::c4::C4ShoalGeometry>,
}

#[cfg(feature = "diagram-c4")]
impl<'parsed> C4FamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<
        &'parsed diagrams::c4::C4DiagramModel,
        merman_render_graph::c4::C4PreparedArtifact,
    > {
        &self.pair
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub(crate) fn shoal(&self) -> Option<&crate::c4::C4ShoalGeometry> {
        self.shoal.as_ref()
    }
}

#[cfg(feature = "diagram-class")]
impl<'parsed> ClassFamilyArtifact<'parsed> {
    pub(crate) const fn pair(&self) -> &FamilyPair<&'parsed ClassDiagram, ClassDiagramLayout> {
        &self.pair
    }

    pub(crate) const fn routes(&self) -> &crate::class::ClassRoutes {
        &self.routes
    }

    pub(crate) const fn render_plan(&self) -> &merman_render_graph::class::ClassRenderPlan {
        &self.render_plan
    }
}

// Layout and rendering share preparation and construct the same artifacts. Keep paint
// fields in these initializers even when the selected outputs omit their readers.
#[derive(Debug)]
#[cfg(feature = "diagram-gantt")]
pub(crate) struct GanttFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::gantt::GanttDiagramRenderModel, GanttDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: crate::gantt::GanttStyle,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    task_source_indices: Vec<usize>,
}

#[derive(Debug)]
#[cfg(feature = "diagram-pie")]
pub(crate) struct PieFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::pie::PieDiagramModel, PieDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    appearance: crate::pie::PieAppearance,
}

#[derive(Debug)]
#[cfg(feature = "diagram-timeline")]
pub(crate) struct TimelineFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::timeline::TimelineDiagramModel, TimelineDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: crate::timeline::TimelineStyle,
}

#[derive(Debug)]
#[cfg(feature = "diagram-journey")]
pub(crate) struct JourneyFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::journey::JourneyDiagramModel, JourneyDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: crate::journey::JourneyStyle,
}

#[cfg(feature = "diagram-journey")]
impl<'parsed> JourneyFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::journey::JourneyDiagramModel, JourneyDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &crate::journey::JourneyStyle {
        &self.style
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-quadrant-chart")]
pub(crate) struct QuadrantChartFamilyArtifact<'parsed> {
    pair: FamilyPair<
        &'parsed diagrams::quadrant_chart::QuadrantChartDiagramModel,
        QuadrantChartDiagramLayout,
    >,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    point_theme: crate::quadrantchart::QuadrantChartPointThemePlan,
}

#[cfg(feature = "diagram-quadrant-chart")]
impl<'parsed> QuadrantChartFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<
        &'parsed diagrams::quadrant_chart::QuadrantChartDiagramModel,
        QuadrantChartDiagramLayout,
    > {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn point_theme(&self) -> &crate::quadrantchart::QuadrantChartPointThemePlan {
        &self.point_theme
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-xychart")]
pub(crate) struct XyChartFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::xy_chart::XyChartDiagramRenderModel, XyChartDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: merman_render_charts::xychart::XyChartStyle,
}

#[derive(Debug)]
#[cfg(feature = "diagram-radar")]
pub(crate) struct RadarFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::radar::RadarDiagramModel, RadarDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: crate::radar::RadarStyle,
}

#[derive(Debug)]
#[cfg(feature = "diagram-sankey")]
pub(crate) struct SankeyFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::sankey::SankeyDiagramModel, SankeyDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: merman_render_charts::sankey::SankeyStyle,
}

#[derive(Debug)]
#[cfg(feature = "diagram-venn")]
pub(crate) struct VennFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::venn::VennDiagramModel, VennDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: merman_render_charts::venn::VennStyle,
}

#[derive(Debug)]
#[cfg(feature = "diagram-zenuml")]
pub(crate) struct ZenumlFamilyArtifact<'parsed> {
    pair: FamilyPair<
        &'parsed diagrams::zenuml::ZenumlDiagramModel,
        crate::zenuml::ZenumlDiagramLayout,
    >,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: crate::zenuml::ZenumlSourceStyle,
}

#[cfg(feature = "diagram-zenuml")]
impl<'parsed> ZenumlFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<
        &'parsed diagrams::zenuml::ZenumlDiagramModel,
        crate::zenuml::ZenumlDiagramLayout,
    > {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &crate::zenuml::ZenumlSourceStyle {
        &self.style
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-event-modeling")]
pub(crate) struct EventModelingFamilyArtifact<'parsed> {
    pair: FamilyPair<
        &'parsed diagrams::event_modeling::EventModelingDiagramModel,
        EventModelingDiagramLayout,
    >,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    prepared: crate::eventmodeling::EventModelingPrepared,
}

#[derive(Debug)]
#[cfg(feature = "diagram-ishikawa")]
pub(crate) struct IshikawaFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::ishikawa::IshikawaDiagramModel, IshikawaDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    text_theme: crate::ishikawa::IshikawaTextThemePlan,
}

#[cfg(feature = "diagram-ishikawa")]
impl<'parsed> IshikawaFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::ishikawa::IshikawaDiagramModel, IshikawaDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn text_theme(&self) -> &crate::ishikawa::IshikawaTextThemePlan {
        &self.text_theme
    }
}

#[cfg(feature = "diagram-event-modeling")]
impl<'parsed> EventModelingFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<
        &'parsed diagrams::event_modeling::EventModelingDiagramModel,
        EventModelingDiagramLayout,
    > {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn prepared(&self) -> &crate::eventmodeling::EventModelingPrepared {
        &self.prepared
    }
}

#[cfg(feature = "diagram-venn")]
impl<'parsed> VennFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::venn::VennDiagramModel, VennDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &merman_render_charts::venn::VennStyle {
        &self.style
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-block")]
pub(crate) struct BlockFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::block::BlockDiagramRenderModel, BlockDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    prepared_labels: crate::block::BlockPreparedLabels,
    #[cfg_attr(not(feature = "parity-svg"), allow(dead_code))]
    node_bindings: crate::block::BlockNodeBindings,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    edge_routes: crate::block::BlockEdgeRoutes,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    typography_theme: crate::block::BlockTypographyThemePlan,
}

#[cfg(feature = "diagram-block")]
impl<'parsed> BlockFamilyArtifact<'parsed> {
    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn prepared_labels(&self) -> &crate::block::BlockPreparedLabels {
        &self.prepared_labels
    }

    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::block::BlockDiagramRenderModel, BlockDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn typography_theme(&self) -> &crate::block::BlockTypographyThemePlan {
        &self.typography_theme
    }

    #[cfg(feature = "parity-svg")]
    pub(crate) const fn node_bindings(&self) -> &crate::block::BlockNodeBindings {
        &self.node_bindings
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn edge_routes(&self) -> &crate::block::BlockEdgeRoutes {
        &self.edge_routes
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-railroad")]
pub(crate) enum RailroadPrepared {
    Layout(RailroadDiagramLayout),
    Render(Box<crate::railroad::PreparedRailroadRender>),
}

#[cfg(feature = "diagram-railroad")]
impl RailroadPrepared {
    pub(crate) fn layout(&self) -> &RailroadDiagramLayout {
        match self {
            Self::Layout(layout) => layout,
            Self::Render(prepared) => prepared.layout(),
        }
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) fn render(&self) -> Option<&crate::railroad::PreparedRailroadRender> {
        match self {
            Self::Layout(_) => None,
            Self::Render(prepared) => Some(prepared),
        }
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-railroad")]
pub(crate) struct RailroadFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::railroad::RailroadDiagramModel, RailroadPrepared>,
}

#[cfg(feature = "diagram-railroad")]
impl<'parsed> RailroadFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::railroad::RailroadDiagramModel, RailroadPrepared> {
        &self.pair
    }

    pub(crate) fn layout(&self) -> &RailroadDiagramLayout {
        self.pair.layout().layout()
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) fn prepared_render(&self) -> Option<&crate::railroad::PreparedRailroadRender> {
        self.pair.layout().render()
    }
}

#[derive(Debug)]
pub(crate) struct ErrorFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::error::ErrorDiagramModel, ErrorDiagramLayout>,
    #[cfg_attr(not(feature = "parity-svg"), allow(dead_code))]
    typography_theme: crate::error::ErrorTypographyThemePlan,
}

impl<'parsed> ErrorFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::error::ErrorDiagramModel, ErrorDiagramLayout> {
        &self.pair
    }

    #[cfg(feature = "parity-svg")]
    pub(crate) const fn typography_theme(&self) -> &crate::error::ErrorTypographyThemePlan {
        &self.typography_theme
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-info")]
pub(crate) struct InfoFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::info::InfoDiagramModel, InfoDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    typography_theme: crate::info::InfoAppearance,
}

#[cfg(feature = "diagram-info")]
impl<'parsed> InfoFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::info::InfoDiagramModel, InfoDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn typography_theme(&self) -> &crate::info::InfoAppearance {
        &self.typography_theme
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-cynefin")]
pub(crate) struct CynefinFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::cynefin::CynefinDiagramModel, CynefinDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: crate::cynefin::CynefinStyle,
}

#[cfg(feature = "diagram-cynefin")]
impl<'parsed> CynefinFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::cynefin::CynefinDiagramModel, CynefinDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &crate::cynefin::CynefinStyle {
        &self.style
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-wardley")]
pub(crate) struct WardleyFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::wardley::WardleyDiagramModel, WardleyDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: crate::wardley::WardleyStyle,
}

#[cfg(feature = "diagram-wardley")]
impl<'parsed> WardleyFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::wardley::WardleyDiagramModel, WardleyDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &crate::wardley::WardleyStyle {
        &self.style
    }
}

#[cfg(feature = "diagram-sankey")]
impl<'parsed> SankeyFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::sankey::SankeyDiagramModel, SankeyDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &merman_render_charts::sankey::SankeyStyle {
        &self.style
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-git-graph")]
pub(crate) struct GitGraphFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::git_graph::GitGraphDiagramModel, GitGraphDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    typography_theme: merman_render_graph::gitgraph::GitGraphTypographyThemePlan,
}

#[cfg(feature = "diagram-git-graph")]
impl<'parsed> GitGraphFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::git_graph::GitGraphDiagramModel, GitGraphDiagramLayout>
    {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn typography_theme(
        &self,
    ) -> &merman_render_graph::gitgraph::GitGraphTypographyThemePlan {
        &self.typography_theme
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-treemap")]
pub(crate) struct TreemapFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::treemap::TreemapDiagramRenderModel, TreemapDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: crate::treemap::TreemapStyle,
}

#[derive(Debug)]
#[cfg(feature = "diagram-requirement")]
pub(crate) struct RequirementFamilyArtifact<'parsed> {
    pair: FamilyPair<
        &'parsed diagrams::requirement::RequirementDiagramModel,
        crate::requirement::RequirementPreparedArtifact,
    >,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    paint_theme: crate::requirement::RequirementPaintThemePlan,
}

#[derive(Debug)]
#[cfg(feature = "diagram-packet")]
pub(crate) struct PacketFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::packet::PacketDiagramModel, PacketDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    style: crate::packet::PacketStyle,
}

#[cfg(feature = "diagram-packet")]
impl<'parsed> PacketFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::packet::PacketDiagramModel, PacketDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &crate::packet::PacketStyle {
        &self.style
    }
}

#[cfg(feature = "diagram-requirement")]
impl<'parsed> RequirementFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<
        &'parsed diagrams::requirement::RequirementDiagramModel,
        crate::requirement::RequirementPreparedArtifact,
    > {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn paint_theme(&self) -> &crate::requirement::RequirementPaintThemePlan {
        &self.paint_theme
    }
}

#[cfg(feature = "diagram-treemap")]
impl<'parsed> TreemapFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::treemap::TreemapDiagramRenderModel, TreemapDiagramLayout>
    {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &crate::treemap::TreemapStyle {
        &self.style
    }
}

#[cfg(feature = "diagram-radar")]
impl<'parsed> RadarFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::radar::RadarDiagramModel, RadarDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &crate::radar::RadarStyle {
        &self.style
    }
}

#[cfg(feature = "diagram-xychart")]
impl<'parsed> XyChartFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::xy_chart::XyChartDiagramRenderModel, XyChartDiagramLayout>
    {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &merman_render_charts::xychart::XyChartStyle {
        &self.style
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-tree-view")]
pub(crate) struct TreeViewFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::tree_view::TreeViewDiagramModel, TreeViewDiagramLayout>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    theme: crate::tree_view::TreeViewCssBinding,
}

#[cfg(feature = "diagram-mindmap")]
pub(crate) type MindmapFamilyArtifact<'parsed> = FamilyPair<
    &'parsed diagrams::mindmap::MindmapDiagramRenderModel,
    crate::mindmap::MindmapPreparedArtifact,
>;

#[derive(Debug)]
#[cfg(feature = "diagram-er")]
pub(crate) struct ErFamilyArtifact<'parsed> {
    pair: FamilyPair<&'parsed diagrams::er::ErDiagramModel, ErDiagramLayout>,
    #[cfg(feature = "layout-shoal-flat")]
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    render_model: Option<diagrams::er::ErDiagramModel>,
    #[cfg_attr(
        not(any(feature = "native-compact", feature = "parity-svg")),
        allow(dead_code)
    )]
    entity_theme: crate::er::ErEntityThemePlan,
    #[cfg_attr(
        not(any(
            feature = "native-compact",
            feature = "parity-svg",
            feature = "layout-shoal-flat"
        )),
        allow(dead_code)
    )]
    routes: crate::er::ErRoutes,
}

#[cfg(feature = "diagram-er")]
impl<'parsed> ErFamilyArtifact<'parsed> {
    #[cfg(any(
        feature = "native-compact",
        feature = "parity-svg",
        feature = "layout-shoal-flat"
    ))]
    pub(crate) const fn routes(&self) -> &crate::er::ErRoutes {
        &self.routes
    }

    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::er::ErDiagramModel, ErDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn entity_theme(&self) -> &crate::er::ErEntityThemePlan {
        &self.entity_theme
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) fn render_model(&self) -> &diagrams::er::ErDiagramModel {
        #[cfg(feature = "layout-shoal-flat")]
        if let Some(model) = &self.render_model {
            return model;
        }
        self.pair.semantic()
    }
}

#[cfg(feature = "diagram-pie")]
impl<'parsed> PieFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::pie::PieDiagramModel, PieDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn appearance(&self) -> &crate::pie::PieAppearance {
        &self.appearance
    }
}

#[cfg(feature = "diagram-timeline")]
impl<'parsed> TimelineFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::timeline::TimelineDiagramModel, TimelineDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &crate::timeline::TimelineStyle {
        &self.style
    }
}

#[cfg(feature = "diagram-tree-view")]
impl<'parsed> TreeViewFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::tree_view::TreeViewDiagramModel, TreeViewDiagramLayout>
    {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn theme(&self) -> &crate::tree_view::TreeViewCssBinding {
        &self.theme
    }
}

#[cfg(feature = "diagram-gantt")]
impl<'parsed> GanttFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<&'parsed diagrams::gantt::GanttDiagramRenderModel, GanttDiagramLayout> {
        &self.pair
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) const fn style(&self) -> &crate::gantt::GanttStyle {
        &self.style
    }

    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    pub(crate) fn task_source_indices(&self) -> &[usize] {
        &self.task_source_indices
    }
}

#[derive(Debug)]
#[cfg(feature = "diagram-state")]
pub(crate) struct StateFamilyArtifact<'parsed> {
    pair: FamilyPair<
        std::borrow::Cow<'parsed, diagrams::state::StateDiagramRenderModel>,
        StateDiagramLayout,
    >,
    #[cfg_attr(
        not(any(
            feature = "parity-svg",
            all(
                feature = "native-compact",
                any(
                    feature = "layout-dagre",
                    feature = "layout-elk",
                    feature = "layout-shoal-flat",
                    feature = "layout-grid",
                    feature = "layout-layered"
                )
            )
        )),
        allow(dead_code)
    )]
    label_sidecar: crate::state::StateLabelSidecar,
    // Shoal also reports placement from these routes in layout-only builds.
    #[cfg_attr(
        not(any(
            feature = "layout-shoal-flat",
            feature = "parity-svg",
            all(
                feature = "native-compact",
                any(
                    feature = "layout-dagre",
                    feature = "layout-elk",
                    feature = "layout-grid",
                    feature = "layout-layered"
                )
            )
        )),
        allow(dead_code)
    )]
    routes: crate::state::StateRoutes,
    #[cfg_attr(
        not(any(
            feature = "parity-svg",
            all(
                feature = "native-compact",
                any(
                    feature = "layout-dagre",
                    feature = "layout-elk",
                    feature = "layout-shoal-flat",
                    feature = "layout-grid",
                    feature = "layout-layered"
                )
            )
        )),
        allow(dead_code)
    )]
    style: crate::state::StateStylePlan,
}

#[cfg(feature = "diagram-state")]
impl<'parsed> StateFamilyArtifact<'parsed> {
    pub(crate) fn pair(
        &self,
    ) -> &FamilyPair<
        std::borrow::Cow<'parsed, diagrams::state::StateDiagramRenderModel>,
        StateDiagramLayout,
    > {
        &self.pair
    }
}

#[cfg(feature = "diagram-state")]
#[cfg(any(
    feature = "parity-svg",
    all(
        feature = "native-compact",
        any(
            feature = "layout-dagre",
            feature = "layout-elk",
            feature = "layout-shoal-flat",
            feature = "layout-grid",
            feature = "layout-layered"
        )
    )
))]
impl StateFamilyArtifact<'_> {
    pub(crate) const fn label_sidecar(&self) -> &crate::state::StateLabelSidecar {
        &self.label_sidecar
    }

    pub(crate) const fn routes(&self) -> &crate::state::StateRoutes {
        &self.routes
    }

    pub(crate) const fn style(&self) -> &crate::state::StateStylePlan {
        &self.style
    }
}

#[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal-flat"))]
#[derive(Debug)]
#[cfg(feature = "diagram-architecture")]
pub(crate) struct ArchitectureFamilyArtifact<'parsed> {
    pair: FamilyPair<
        &'parsed diagrams::architecture::ArchitectureDiagramModel,
        merman_render_graph::architecture::ArchitecturePreparedArtifact,
    >,
    #[cfg(feature = "layout-shoal-flat")]
    shoal: Option<crate::architecture::ArchitectureShoalGeometry>,
}

#[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal-flat"))]
#[cfg(feature = "diagram-architecture")]
impl<'parsed> ArchitectureFamilyArtifact<'parsed> {
    pub(crate) const fn pair(
        &self,
    ) -> &FamilyPair<
        &'parsed diagrams::architecture::ArchitectureDiagramModel,
        merman_render_graph::architecture::ArchitecturePreparedArtifact,
    > {
        &self.pair
    }

    #[cfg(feature = "layout-shoal-flat")]
    pub(crate) fn shoal(&self) -> Option<&crate::architecture::ArchitectureShoalGeometry> {
        self.shoal.as_ref()
    }
}

#[derive(Debug)]
pub(crate) enum BuiltinFamilyArtifact<'parsed> {
    #[cfg(feature = "diagram-agentflow")]
    Agentflow {
        semantic: &'parsed diagrams::agentflow::AgentflowDiagramRenderModel,
        flow: Box<FlowchartFamilyArtifact<'parsed, FlowchartLayout>>,
        projected_metadata: Box<PresentationMetadata>,
    },
    Error(Box<ErrorFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-mindmap")]
    Mindmap(Box<MindmapFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-state")]
    State(Box<StateFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-sequence")]
    Sequence(
        Box<
            FamilyPair<
                &'parsed diagrams::sequence::SequenceDiagramModel,
                merman_render_sequence::preparation::SequencePreparedArtifact,
            >,
        >,
    ),
    #[cfg(feature = "diagram-zenuml")]
    Zenuml(Box<ZenumlFamilyArtifact<'parsed>>),
    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
    Flowchart(Box<FlowchartFamilyArtifact<'parsed, FlowchartLayout>>),
    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
    Swimlane(Box<FlowchartFamilyArtifact<'parsed, SwimlaneLayout>>),
    #[cfg(all(
        feature = "diagram-swimlane",
        any(feature = "layout-grid", feature = "layout-layered")
    ))]
    SwimlaneFlowchart(Box<FlowchartFamilyArtifact<'parsed, FlowchartLayout>>),
    #[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal-flat"))]
    #[cfg(feature = "diagram-architecture")]
    Architecture(Box<ArchitectureFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-class")]
    Class(Box<ClassFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-c4")]
    C4(Box<C4FamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-cynefin")]
    Cynefin(Box<CynefinFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-wardley")]
    Wardley(Box<WardleyFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-railroad")]
    Railroad(Box<RailroadFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-kanban")]
    Kanban(
        Box<
            FamilyPair<
                &'parsed diagrams::kanban::KanbanDiagramRenderModel,
                crate::kanban::KanbanPreparedArtifact,
            >,
        >,
    ),
    #[cfg(feature = "diagram-gantt")]
    Gantt(Box<GanttFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-pie")]
    Pie(Box<PieFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-packet")]
    Packet(Box<PacketFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-timeline")]
    Timeline(Box<TimelineFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-journey")]
    Journey(Box<JourneyFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-requirement")]
    Requirement(Box<RequirementFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-sankey")]
    Sankey(Box<SankeyFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-radar")]
    Radar(Box<RadarFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-info")]
    Info(Box<InfoFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-treemap")]
    Treemap(Box<TreemapFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-block")]
    Block(Box<BlockFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-er")]
    Er(Box<ErFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-quadrant-chart")]
    QuadrantChart(Box<QuadrantChartFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-xychart")]
    XyChart(Box<XyChartFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-git-graph")]
    GitGraph(Box<GitGraphFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-tree-view")]
    TreeView(Box<TreeViewFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-json")]
    Json(Box<FamilyPair<&'parsed diagrams::json::JsonDiagramModel, JsonDiagramLayout>>),
    #[cfg(feature = "diagram-ishikawa")]
    Ishikawa(Box<IshikawaFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-event-modeling")]
    EventModeling(Box<EventModelingFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-venn")]
    Venn(Box<VennFamilyArtifact<'parsed>>),
    #[cfg(feature = "diagram-usecase")]
    Usecase(
        Box<
            FamilyPair<
                &'parsed diagrams::usecase::UsecaseDiagramModel,
                crate::usecase::UsecasePreparedArtifact,
            >,
        >,
    ),
}

// The ordered JSON value preserves field order and stores floats as f64. Keep these wire
// fields in declaration order and serialize floating-point geometry as f64 for byte parity.
#[derive(serde::Serialize)]
struct LayoutGeometryProjection<'a> {
    schema_version: u32,
    family_id: DiagramFamilyId,
    diagram_type: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    layout_adaptation: Option<crate::LayoutAdaptationObservation>,
    layout: LayoutProjection<'a>,
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
#[derive(serde::Serialize)]
#[serde(untagged)]
enum FlowchartLayoutProjection<'a> {
    Materialized(&'a FlowchartLayout),
    #[cfg(feature = "layout-shoal-flat")]
    Projected {
        nodes: &'a [LayoutNode],
        #[serde(rename = "shapeGeometries", skip_serializing_if = "<[_]>::is_empty")]
        shape_geometries: &'a [merman_render_flow::shape_geometry::FlowchartShapeGeometry],
        edges: crate::flowchart::shoal::BorrowedLayoutEdges<'a>,
        clusters: &'a [LayoutCluster],
        bounds: &'a Option<Bounds>,
    },
}

#[cfg(any(
    feature = "diagram-flowchart",
    feature = "diagram-swimlane",
    feature = "diagram-agentflow"
))]
fn project_flowchart_layout<'a>(
    artifact: &'a FlowchartFamilyArtifact<'_, FlowchartLayout>,
) -> Result<FlowchartLayoutProjection<'a>> {
    let layout = artifact.pair.layout();
    #[cfg(feature = "layout-shoal-flat")]
    if let Some(geometry) = layout.route_contract.flowchart_svg_edges() {
        let model = crate::flowchart::FlowchartRenderModelRef::new(
            artifact.pair.semantic(),
            artifact.render_context(),
        );
        return Ok(FlowchartLayoutProjection::Projected {
            nodes: &layout.nodes,
            shape_geometries: &layout.shape_geometries,
            edges: crate::flowchart::shoal::BorrowedLayoutEdges::new(
                model,
                &layout.edge_owners,
                geometry,
            )?,
            clusters: &layout.clusters,
            bounds: &layout.bounds,
        });
    }
    Ok(FlowchartLayoutProjection::Materialized(layout))
}

#[derive(serde::Serialize)]
enum LayoutProjection<'a> {
    #[cfg(feature = "diagram-agentflow")]
    AgentflowDiagram(FlowchartLayoutProjection<'a>),
    #[cfg(feature = "diagram-block")]
    BlockDiagram(&'a BlockDiagramLayout),
    #[cfg(feature = "diagram-requirement")]
    RequirementDiagram(&'a RequirementDiagramLayout),
    #[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal-flat"))]
    #[cfg(feature = "diagram-architecture")]
    ArchitectureDiagram(&'a ArchitectureDiagramLayout),
    #[cfg(feature = "diagram-mindmap")]
    MindmapDiagram(&'a MindmapDiagramLayout),
    #[cfg(feature = "diagram-sankey")]
    SankeyDiagram(&'a SankeyDiagramLayout),
    #[cfg(feature = "diagram-radar")]
    RadarDiagram(&'a RadarDiagramLayout),
    #[cfg(feature = "diagram-treemap")]
    TreemapDiagram(&'a TreemapDiagramLayout),
    #[cfg(feature = "diagram-venn")]
    VennDiagram(&'a VennDiagramLayout),
    #[cfg(feature = "diagram-usecase")]
    UsecaseDiagram(&'a crate::usecase::UsecaseDiagramLayout),
    #[cfg(feature = "diagram-xychart")]
    XyChartDiagram(&'a XyChartDiagramLayout),
    #[cfg(feature = "diagram-quadrant-chart")]
    QuadrantChartDiagram(&'a QuadrantChartDiagramLayout),
    #[serde(rename = "FlowchartV2")]
    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
    Flowchart(FlowchartLayoutProjection<'a>),
    #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
    SwimlaneDiagram(&'a SwimlaneLayout),
    #[serde(rename = "StateDiagramV2")]
    #[cfg(feature = "diagram-state")]
    StateDiagram(&'a StateDiagramLayout),
    #[serde(rename = "ClassDiagramV2")]
    #[cfg(feature = "diagram-class")]
    ClassDiagram(&'a ClassDiagramLayout),
    #[cfg(feature = "diagram-er")]
    ErDiagram(&'a ErDiagramLayout),
    #[cfg(feature = "diagram-sequence")]
    SequenceDiagram(&'a SequenceDiagramLayout),
    #[cfg(feature = "diagram-zenuml")]
    ZenumlDiagram(&'a crate::zenuml::ZenumlDiagramLayout),
    #[cfg(feature = "diagram-info")]
    InfoDiagram(&'a InfoDiagramLayout),
    #[cfg(feature = "diagram-packet")]
    PacketDiagram(&'a PacketDiagramLayout),
    #[cfg(feature = "diagram-timeline")]
    TimelineDiagram(&'a TimelineDiagramLayout),
    #[cfg(feature = "diagram-pie")]
    PieDiagram(&'a PieDiagramLayout),
    #[cfg(feature = "diagram-journey")]
    JourneyDiagram(&'a JourneyDiagramLayout),
    #[cfg(feature = "diagram-kanban")]
    KanbanDiagram(&'a KanbanDiagramLayout),
    #[cfg(feature = "diagram-git-graph")]
    GitGraphDiagram(&'a GitGraphDiagramLayout),
    #[cfg(feature = "diagram-tree-view")]
    TreeViewDiagram(&'a TreeViewDiagramLayout),
    #[cfg(feature = "diagram-json")]
    JsonDiagram(&'a JsonDiagramLayout),
    #[cfg(feature = "diagram-ishikawa")]
    IshikawaDiagram(&'a IshikawaDiagramLayout),
    #[cfg(feature = "diagram-event-modeling")]
    EventModelingDiagram(&'a EventModelingDiagramLayout),
    #[cfg(feature = "diagram-cynefin")]
    CynefinDiagram(&'a CynefinDiagramLayout),
    #[cfg(feature = "diagram-wardley")]
    WardleyDiagram(&'a WardleyDiagramLayout),
    #[cfg(feature = "diagram-railroad")]
    RailroadDiagram(&'a RailroadDiagramLayout),
    #[cfg(feature = "diagram-gantt")]
    GanttDiagram(&'a GanttDiagramLayout),
    #[cfg(feature = "diagram-c4")]
    C4Diagram(&'a C4DiagramLayout),
    ErrorDiagram(&'a ErrorDiagramLayout),
}

impl BuiltinFamilyArtifact<'_> {
    pub fn family_id(&self) -> DiagramFamilyId {
        match self {
            Self::Error(_) => DiagramFamilyId::ERROR,
            #[cfg(feature = "diagram-mindmap")]
            Self::Mindmap(_) => DiagramFamilyId::MINDMAP,
            #[cfg(feature = "diagram-state")]
            Self::State(_) => DiagramFamilyId::STATE,
            #[cfg(feature = "diagram-sequence")]
            Self::Sequence(_) => DiagramFamilyId::SEQUENCE,
            #[cfg(feature = "diagram-zenuml")]
            Self::Zenuml(_) => DiagramFamilyId::ZENUML,
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            Self::Flowchart(_) => DiagramFamilyId::FLOWCHART,
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            Self::Swimlane(_) => DiagramFamilyId::SWIMLANE,
            #[cfg(all(
                feature = "diagram-swimlane",
                any(feature = "layout-grid", feature = "layout-layered")
            ))]
            Self::SwimlaneFlowchart(_) => DiagramFamilyId::SWIMLANE,
            #[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal-flat"))]
            #[cfg(feature = "diagram-architecture")]
            Self::Architecture(_) => DiagramFamilyId::ARCHITECTURE,
            #[cfg(feature = "diagram-class")]
            Self::Class(_) => DiagramFamilyId::CLASS,
            #[cfg(feature = "diagram-c4")]
            Self::C4(_) => DiagramFamilyId::C4,
            #[cfg(feature = "diagram-cynefin")]
            Self::Cynefin(_) => DiagramFamilyId::CYNEFIN,
            #[cfg(feature = "diagram-wardley")]
            Self::Wardley(_) => DiagramFamilyId::WARDLEY,
            #[cfg(feature = "diagram-railroad")]
            Self::Railroad(_) => DiagramFamilyId::RAILROAD,
            #[cfg(feature = "diagram-kanban")]
            Self::Kanban(_) => DiagramFamilyId::KANBAN,
            #[cfg(feature = "diagram-gantt")]
            Self::Gantt(_) => DiagramFamilyId::GANTT,
            #[cfg(feature = "diagram-pie")]
            Self::Pie(_) => DiagramFamilyId::PIE,
            #[cfg(feature = "diagram-packet")]
            Self::Packet(_) => DiagramFamilyId::PACKET,
            #[cfg(feature = "diagram-timeline")]
            Self::Timeline(_) => DiagramFamilyId::TIMELINE,
            #[cfg(feature = "diagram-journey")]
            Self::Journey(_) => DiagramFamilyId::JOURNEY,
            #[cfg(feature = "diagram-requirement")]
            Self::Requirement(_) => DiagramFamilyId::REQUIREMENT,
            #[cfg(feature = "diagram-sankey")]
            Self::Sankey(_) => DiagramFamilyId::SANKEY,
            #[cfg(feature = "diagram-radar")]
            Self::Radar(_) => DiagramFamilyId::RADAR,
            #[cfg(feature = "diagram-info")]
            Self::Info(_) => DiagramFamilyId::INFO,
            #[cfg(feature = "diagram-treemap")]
            Self::Treemap(_) => DiagramFamilyId::TREEMAP,
            #[cfg(feature = "diagram-block")]
            Self::Block(_) => DiagramFamilyId::BLOCK,
            #[cfg(feature = "diagram-er")]
            Self::Er(_) => DiagramFamilyId::ER,
            #[cfg(feature = "diagram-quadrant-chart")]
            Self::QuadrantChart(_) => DiagramFamilyId::QUADRANT_CHART,
            #[cfg(feature = "diagram-xychart")]
            Self::XyChart(_) => DiagramFamilyId::XY_CHART,
            #[cfg(feature = "diagram-git-graph")]
            Self::GitGraph(_) => DiagramFamilyId::GIT_GRAPH,
            #[cfg(feature = "diagram-tree-view")]
            Self::TreeView(_) => DiagramFamilyId::TREE_VIEW,
            #[cfg(feature = "diagram-json")]
            Self::Json(_) => DiagramFamilyId::JSON,
            #[cfg(feature = "diagram-ishikawa")]
            Self::Ishikawa(_) => DiagramFamilyId::ISHIKAWA,
            #[cfg(feature = "diagram-event-modeling")]
            Self::EventModeling(_) => DiagramFamilyId::EVENT_MODELING,
            #[cfg(feature = "diagram-venn")]
            Self::Venn(_) => DiagramFamilyId::VENN,
            #[cfg(feature = "diagram-agentflow")]
            Self::Agentflow { .. } => DiagramFamilyId::AGENTFLOW,
            #[cfg(feature = "diagram-usecase")]
            Self::Usecase(_) => DiagramFamilyId::USECASE,
        }
    }

    fn prepared_math_evidence(&self) -> PreparedMathEvidenceLease {
        match self {
            #[cfg(feature = "diagram-agentflow")]
            Self::Agentflow { flow, .. } => flow.paint.prepared_math_evidence(),
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            Self::Flowchart(artifact) => artifact.paint.prepared_math_evidence(),
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            Self::Swimlane(artifact) => artifact.paint.prepared_math_evidence(),
            #[cfg(all(
                feature = "diagram-swimlane",
                any(feature = "layout-grid", feature = "layout-layered")
            ))]
            Self::SwimlaneFlowchart(artifact) => artifact.paint.prepared_math_evidence(),
            #[cfg(feature = "diagram-sequence")]
            Self::Sequence(artifact) => artifact.layout.math_sidecar().prepared_math_evidence(),
            #[cfg(feature = "diagram-usecase")]
            Self::Usecase(artifact) => artifact.layout().math_evidence.clone(),
            #[cfg(feature = "diagram-class")]
            Self::Class(artifact) => artifact.render_plan().math_evidence(),
            #[cfg(feature = "diagram-mindmap")]
            Self::Mindmap(artifact) => artifact.layout().math_evidence(),
            _ => PreparedMathEvidenceLease::default(),
        }
    }

    fn compatibility_json(
        &self,
        metadata: &PresentationMetadata,
        output_context: &PresentationContext,
        control: &merman_model::OperationControl,
    ) -> Result<ManagedJson> {
        let control = control.for_phase(OperationPhase::Semantic);
        control.checkpoint()?;
        match self {
            #[cfg(feature = "diagram-agentflow")]
            Self::Agentflow { semantic, .. } => semantic
                .compatibility_json_with_context_controlled(metadata, output_context, &control)?
                .map_err(Error::SemanticProjection),
            Self::Error(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-mindmap")]
            Self::Mindmap(artifact) => {
                artifact.compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-state")]
            Self::State(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-sequence")]
            Self::Sequence(pair) => pair.compatibility_json(metadata, output_context, &control),
            #[cfg(feature = "diagram-zenuml")]
            Self::Zenuml(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            Self::Flowchart(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            Self::Swimlane(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(all(
                feature = "diagram-swimlane",
                any(feature = "layout-grid", feature = "layout-layered")
            ))]
            Self::SwimlaneFlowchart(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal-flat"))]
            #[cfg(feature = "diagram-architecture")]
            Self::Architecture(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-class")]
            Self::Class(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-c4")]
            Self::C4(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-cynefin")]
            Self::Cynefin(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-wardley")]
            Self::Wardley(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-railroad")]
            Self::Railroad(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-kanban")]
            Self::Kanban(pair) => pair.compatibility_json(metadata, output_context, &control),
            #[cfg(feature = "diagram-gantt")]
            Self::Gantt(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-pie")]
            Self::Pie(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-packet")]
            Self::Packet(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-timeline")]
            Self::Timeline(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-journey")]
            Self::Journey(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-requirement")]
            Self::Requirement(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-sankey")]
            Self::Sankey(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-radar")]
            Self::Radar(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-info")]
            Self::Info(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-treemap")]
            Self::Treemap(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-block")]
            Self::Block(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-er")]
            Self::Er(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-quadrant-chart")]
            Self::QuadrantChart(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-xychart")]
            Self::XyChart(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-git-graph")]
            Self::GitGraph(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-tree-view")]
            Self::TreeView(artifact) => {
                artifact
                    .pair
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-json")]
            Self::Json(pair) => pair.compatibility_json(metadata, output_context, &control),
            #[cfg(feature = "diagram-ishikawa")]
            Self::Ishikawa(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-event-modeling")]
            Self::EventModeling(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-venn")]
            Self::Venn(artifact) => {
                artifact
                    .pair()
                    .compatibility_json(metadata, output_context, &control)
            }
            #[cfg(feature = "diagram-usecase")]
            Self::Usecase(pair) => pair.compatibility_json(metadata, output_context, &control),
        }
    }

    fn layout_projection(&self) -> Result<LayoutProjection<'_>> {
        Ok(match self {
            #[cfg(feature = "diagram-agentflow")]
            Self::Agentflow { flow, .. } => {
                LayoutProjection::AgentflowDiagram(project_flowchart_layout(flow)?)
            }
            Self::Error(artifact) => LayoutProjection::ErrorDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-mindmap")]
            Self::Mindmap(artifact) => LayoutProjection::MindmapDiagram(artifact.layout().layout()),
            #[cfg(feature = "diagram-state")]
            Self::State(artifact) => LayoutProjection::StateDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-sequence")]
            Self::Sequence(pair) => LayoutProjection::SequenceDiagram(pair.layout().layout()),
            #[cfg(feature = "diagram-zenuml")]
            Self::Zenuml(artifact) => LayoutProjection::ZenumlDiagram(artifact.pair().layout()),
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            Self::Flowchart(artifact) => {
                LayoutProjection::Flowchart(project_flowchart_layout(artifact)?)
            }
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            Self::Swimlane(artifact) => LayoutProjection::SwimlaneDiagram(artifact.pair.layout()),
            #[cfg(all(
                feature = "diagram-swimlane",
                any(feature = "layout-grid", feature = "layout-layered")
            ))]
            Self::SwimlaneFlowchart(artifact) => {
                LayoutProjection::Flowchart(project_flowchart_layout(artifact)?)
            }
            #[cfg(any(feature = "layout-cytoscape", feature = "layout-shoal-flat"))]
            #[cfg(feature = "diagram-architecture")]
            Self::Architecture(artifact) => {
                LayoutProjection::ArchitectureDiagram(artifact.pair.layout().layout())
            }
            #[cfg(feature = "diagram-class")]
            Self::Class(artifact) => LayoutProjection::ClassDiagram(artifact.pair.layout()),
            #[cfg(feature = "diagram-c4")]
            Self::C4(artifact) => LayoutProjection::C4Diagram(artifact.pair.layout().layout()),
            #[cfg(feature = "diagram-cynefin")]
            Self::Cynefin(artifact) => LayoutProjection::CynefinDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-wardley")]
            Self::Wardley(artifact) => LayoutProjection::WardleyDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-railroad")]
            Self::Railroad(artifact) => LayoutProjection::RailroadDiagram(artifact.layout()),
            #[cfg(feature = "diagram-kanban")]
            Self::Kanban(pair) => LayoutProjection::KanbanDiagram(pair.layout().layout()),
            #[cfg(feature = "diagram-gantt")]
            Self::Gantt(artifact) => LayoutProjection::GanttDiagram(artifact.pair.layout()),
            #[cfg(feature = "diagram-pie")]
            Self::Pie(artifact) => LayoutProjection::PieDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-packet")]
            Self::Packet(artifact) => LayoutProjection::PacketDiagram(artifact.pair.layout()),
            #[cfg(feature = "diagram-timeline")]
            Self::Timeline(artifact) => LayoutProjection::TimelineDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-journey")]
            Self::Journey(artifact) => LayoutProjection::JourneyDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-requirement")]
            Self::Requirement(artifact) => {
                LayoutProjection::RequirementDiagram(artifact.pair().layout().layout())
            }
            #[cfg(feature = "diagram-sankey")]
            Self::Sankey(artifact) => LayoutProjection::SankeyDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-radar")]
            Self::Radar(artifact) => LayoutProjection::RadarDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-info")]
            Self::Info(artifact) => LayoutProjection::InfoDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-treemap")]
            Self::Treemap(artifact) => LayoutProjection::TreemapDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-block")]
            Self::Block(artifact) => LayoutProjection::BlockDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-er")]
            Self::Er(artifact) => LayoutProjection::ErDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-quadrant-chart")]
            Self::QuadrantChart(artifact) => {
                LayoutProjection::QuadrantChartDiagram(artifact.pair().layout())
            }
            #[cfg(feature = "diagram-xychart")]
            Self::XyChart(artifact) => LayoutProjection::XyChartDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-git-graph")]
            Self::GitGraph(artifact) => LayoutProjection::GitGraphDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-tree-view")]
            Self::TreeView(artifact) => LayoutProjection::TreeViewDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-json")]
            Self::Json(pair) => LayoutProjection::JsonDiagram(pair.layout()),
            #[cfg(feature = "diagram-ishikawa")]
            Self::Ishikawa(artifact) => LayoutProjection::IshikawaDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-event-modeling")]
            Self::EventModeling(artifact) => {
                LayoutProjection::EventModelingDiagram(artifact.pair().layout())
            }
            #[cfg(feature = "diagram-venn")]
            Self::Venn(artifact) => LayoutProjection::VennDiagram(artifact.pair().layout()),
            #[cfg(feature = "diagram-usecase")]
            Self::Usecase(pair) => LayoutProjection::UsecaseDiagram(pair.layout().layout()),
        })
    }
}

pub struct FamilyRenderArtifact<'parsed> {
    metadata: &'parsed PresentationMetadata,
    output_context: &'parsed PresentationContext,
    family: BuiltinFamilyArtifact<'parsed>,
    required_capabilities: Vec<RenderCapability>,
    context: FamilyRenderContext,
}

/// Owned projection of the Gantt time scale used by comparison tooling.
///
/// The projection deliberately hides the full family layout. Its inverse uses the same rounded
/// pixel mapping as the renderer, so coordinates that fall between representable task times return
/// `None` instead of inventing a timestamp.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GanttTimeAxisDiagnostics {
    min_ms: i64,
    max_ms: i64,
    left_x: f64,
    drawable_width: f64,
}

impl GanttTimeAxisDiagnostics {
    #[cfg(feature = "diagram-gantt")]
    fn from_layout(layout: &GanttDiagramLayout) -> Option<Self> {
        let min_ms = layout.tasks.iter().map(|task| task.start_ms).min()?;
        let max_ms = layout.tasks.iter().map(|task| task.end_ms).max()?;
        if max_ms <= min_ms {
            return None;
        }

        let left_x = layout.left_padding;
        let drawable_width = (layout.width - layout.left_padding - layout.right_padding).max(1.0);
        if !left_x.is_finite() || !drawable_width.is_finite() {
            return None;
        }

        Some(Self {
            min_ms,
            max_ms,
            left_x,
            drawable_width,
        })
    }

    /// Resolves an exact rendered x coordinate back to a Unix timestamp in milliseconds.
    pub fn unix_millis_at_rendered_x(&self, target_x: f64) -> Option<i64> {
        if !target_x.is_finite() {
            return None;
        }

        let span_ms = (i128::from(self.max_ms) - i128::from(self.min_ms)) as f64;
        let scaled_x = target_x - self.left_x;
        if !span_ms.is_finite() || !scaled_x.is_finite() {
            return None;
        }

        let estimate = self.min_ms as f64 + span_ms * (scaled_x / self.drawable_width);
        if !estimate.is_finite() {
            return None;
        }

        let mut lo = estimate.round() as i64;
        let mut hi = lo;
        let mut step = 1_i64;
        for _ in 0..80 {
            if self.rendered_x(lo)? <= target_x {
                break;
            }
            hi = lo;
            lo = lo.saturating_sub(step);
            step = step.saturating_mul(2);
        }

        step = 1;
        for _ in 0..80 {
            if self.rendered_x(hi)? >= target_x {
                break;
            }
            lo = hi;
            hi = hi.saturating_add(step);
            step = step.saturating_mul(2);
        }

        let lo_x = self.rendered_x(lo)?;
        let hi_x = self.rendered_x(hi)?;
        if !(lo_x <= target_x && target_x <= hi_x) {
            return None;
        }

        while lo < hi {
            let half_distance = ((i128::from(hi) - i128::from(lo)) / 2) as i64;
            let mid = lo + half_distance;
            if self.rendered_x(mid)? < target_x {
                lo = mid.saturating_add(1);
            } else {
                hi = mid;
            }
        }

        (self.rendered_x(lo)? == target_x).then_some(lo)
    }

    fn rendered_x(&self, unix_millis: i64) -> Option<f64> {
        let offset_ms = (i128::from(unix_millis) - i128::from(self.min_ms)) as f64;
        let span_ms = (i128::from(self.max_ms) - i128::from(self.min_ms)) as f64;
        let x = self.left_x + (offset_ms / span_ms * self.drawable_width).round();
        x.is_finite().then_some(x)
    }
}

/// A completed family SVG produced by the canonical typed render operation.
///
/// Root completion evidence is private to the renderer and cannot be named by callers:
///
/// ```compile_fail
/// use merman_render::svg::RootedSvg;
/// ```
///
/// A raw string cannot be substituted for a completed family SVG:
///
/// ```compile_fail
/// use merman_render::family::RenderedFamilySvg;
///
/// let forged: RenderedFamilySvg = String::from("<svg xmlns=\"http://www.w3.org/2000/svg\"/>");
/// ```
pub struct RenderedFamilySvg {
    layout_adaptation: Option<crate::LayoutAdaptationObservation>,
    shoal_layout_frame: Option<Arc<crate::ShoalLayoutFrame>>,
    svg: String,
    output_profile: SvgOutputProfile,
    prepared_math_evidence: PreparedMathEvidenceLease,
    prepared_math_evidence_valid: bool,
    native_math_fallback_count: usize,
    family_id: DiagramFamilyId,
    output_mutated: bool,
    metadata: PresentationMetadata,
    required_capabilities: Vec<RenderCapability>,
    session: RenderSession,
}

/// Opaque output paired with the family report frozen after all requested SVG work.
///
/// The live [`RenderSession`] remains in pre-completion SVG types so pipelines can record their
/// measurements. Converting to this type replaces that mutable session with [`RenderSessionReport`].
/// Completion therefore exposes no route for recording more measurements:
///
/// ```compile_fail
/// use merman_render::family::FamilyRenderCompletion;
///
/// fn measure_after_completion(completion: FamilyRenderCompletion<String>) {
///     let _ = completion.session();
/// }
/// ```
///
/// An output and a report from separate renders cannot be assembled into a completion:
///
/// ```compile_fail
/// use merman_render::family::{FamilyRenderCompletion, FamilyRenderReport};
/// use merman_render::svg::ResvgCompatibleSvg;
///
/// fn rebind(output: ResvgCompatibleSvg, report: FamilyRenderReport) {
///     let _ = FamilyRenderCompletion { output, report };
/// }
/// ```
#[must_use = "completed render output and its frozen report should be consumed together"]
pub struct FamilyRenderCompletion<T> {
    layout_adaptation: Option<crate::LayoutAdaptationObservation>,
    shoal_layout_frame: Option<Arc<crate::ShoalLayoutFrame>>,
    output: T,
    report: FamilyRenderReport,
}

impl<T> FamilyRenderCompletion<T> {
    /// Placement observations retained independently of theme and admission reports.
    pub const fn layout_adaptation(&self) -> Option<crate::LayoutAdaptationObservation> {
        self.layout_adaptation
    }

    /// Returns the requested placement hints from the completed Shoal render.
    pub fn shoal_layout_frame(&self) -> Option<Arc<crate::ShoalLayoutFrame>> {
        self.shoal_layout_frame.clone()
    }

    pub const fn output(&self) -> &T {
        &self.output
    }

    pub const fn report(&self) -> &FamilyRenderReport {
        &self.report
    }

    pub fn into_output_and_report(self) -> (T, FamilyRenderReport) {
        (self.output, self.report)
    }
}

impl RenderedFamilySvg {
    /// Identifies the producer that successfully emitted the SVG draft.
    pub const fn output_profile(&self) -> SvgOutputProfile {
        self.output_profile
    }

    pub fn svg(&self) -> &str {
        &self.svg
    }

    /// Returns the requested placement hints from this successful Shoal render.
    pub fn shoal_layout_frame(&self) -> Option<Arc<crate::ShoalLayoutFrame>> {
        self.shoal_layout_frame.clone()
    }

    pub fn metadata(&self) -> &PresentationMetadata {
        &self.metadata
    }

    pub fn family_kind(&self) -> RenderFamilyKind {
        RenderFamilyKind::from_family_id(self.family_id())
    }

    pub fn family_id(&self) -> DiagramFamilyId {
        self.family_id
    }

    /// Returns the optional capabilities admitted during this artifact's preparation.
    pub fn required_capabilities(&self) -> &[RenderCapability] {
        &self.required_capabilities
    }

    /// Applies an output pipeline while retaining the renderer-owned family capability.
    pub fn apply_pipeline(mut self, pipeline: &SvgPipeline) -> Result<Self> {
        self.session.checkpoint(OperationPhase::Postprocess)?;
        pipeline.validate_output_profile(self.output_profile, Some(self.family_id()))?;
        if self.output_profile == SvgOutputProfile::NativeCompact
            && !pipeline.has_any_postprocessors(Some(self.family_id()))
            && !pipeline.requires_inline_or_id_processing()
        {
            return Ok(self);
        }
        let output_metadata = self.output_metadata()?;
        #[cfg(feature = "svg-inline-contract")]
        if self.output_profile == SvgOutputProfile::NativeCompact
            && pipeline.supports_compact_inline(&output_metadata)
        {
            self.svg =
                pipeline.process_compact_inline(self.svg, &output_metadata, &self.session)?;
            self.output_mutated |= pipeline.has_host_postprocessors(output_metadata.family_id());
            self.session.checkpoint(OperationPhase::Postprocess)?;
            return Ok(self);
        }
        let source_svg = std::mem::take(&mut self.svg);
        // NativeCompact already emitted or applied native math fallback directly in its scene;
        // do not re-run HTML math fallback/projection against Parity placeholder markers.
        let prepared_math_evidence = (self.output_profile != SvgOutputProfile::NativeCompact
            && self.prepared_math_evidence_valid)
            .then_some(&self.prepared_math_evidence);
        let (processed_svg, native_math_fallback_count) = pipeline
            .process_generated_with_metadata_and_math_evidence(
                source_svg,
                &output_metadata,
                &self.session,
                prepared_math_evidence,
            )?;
        self.svg = processed_svg;
        if native_math_fallback_count != 0 {
            self.prepared_math_evidence = self.prepared_math_evidence.without_unavailable();
            self.native_math_fallback_count += native_math_fallback_count;
        }
        self.session.work_meter().preflight_svg_byte_count(
            self.svg.len(),
            ResourceLimitPhase::SvgPostprocess,
            OperationPhase::Postprocess,
        )?;
        self.output_mutated |= pipeline.has_host_postprocessors(output_metadata.family_id());
        self.session.checkpoint(OperationPhase::Postprocess)?;
        Ok(self)
    }

    /// Finalizes the typed family output for resvg/raster consumption.
    pub fn finalize_resvg(self, pipeline: &SvgPipeline) -> Result<RenderedResvgCompatibleSvg> {
        self.session.checkpoint(OperationPhase::Export)?;
        if self.output_profile == SvgOutputProfile::NativeCompact {
            return Err(Error::UnsupportedSvgOutputProfile {
                profile: self.output_profile,
                reason: "the compact profile is available only for standalone SVG",
            });
        }
        let output_metadata = self.output_metadata()?;
        let prepared_math_evidence_valid = self.prepared_math_evidence_valid;
        if !self.prepared_math_evidence.is_empty() && !prepared_math_evidence_valid {
            return Err(Error::svg_postprocess(
                "prepared-math-terminal-receipt",
                "renderer-owned prepared-math evidence was invalidated before native projection",
            ));
        }
        let prepared_math_evidence = if prepared_math_evidence_valid {
            self.prepared_math_evidence
        } else {
            PreparedMathEvidenceLease::default()
        };
        let svg = pipeline.process_owned_resvg_compatible_with_metadata_and_evidence(
            self.svg,
            &output_metadata,
            &self.session,
            prepared_math_evidence,
            self.native_math_fallback_count,
        )?;
        self.session.work_meter().preflight_svg_byte_count(
            svg.as_str().len(),
            ResourceLimitPhase::SvgPostprocess,
            OperationPhase::Export,
        )?;
        let output_mutated =
            self.output_mutated || pipeline.has_host_postprocessors(output_metadata.family_id());
        self.session.checkpoint(OperationPhase::Export)?;
        Ok(RenderedResvgCompatibleSvg {
            layout_adaptation: self.layout_adaptation,
            shoal_layout_frame: self.shoal_layout_frame,
            svg,
            family_id: self.family_id,
            diagram_type: self.metadata.diagram_type,
            diagram_title: self.metadata.title,
            output_mutated,
            session: self.session,
        })
    }

    /// Completes the exact artifact selected for the standalone SVG target.
    pub fn finalize_standalone(
        self,
        pipeline: Option<&SvgPipeline>,
    ) -> Result<RenderedStandaloneSvg> {
        #[cfg(feature = "benchmark-stages")]
        let _stage = merman_model::benchmark_stages::enter(
            merman_model::benchmark_stages::Stage::Postprocess,
        );
        if self.output_profile == SvgOutputProfile::NativeCompact {
            if let Some(pipeline) = pipeline {
                let family = Some(self.family_id());
                pipeline.validate_output_profile(self.output_profile, family)?;
                if pipeline.has_any_postprocessors(family)
                    || pipeline.requires_inline_or_id_processing()
                {
                    return self
                        .apply_pipeline(pipeline)?
                        .finalize_exact_standalone(pipeline, false);
                }
            }
            return self.finalize_exact_standalone(&SvgPipeline::parity(), false);
        }
        match pipeline {
            Some(pipeline) if pipeline.preset() == SvgPipelinePreset::ResvgSafe => self
                .finalize_resvg(pipeline)
                .map(RenderedResvgCompatibleSvg::into_standalone),
            Some(pipeline) => {
                let split_publication = pipeline.splits_publication(
                    self.prepared_math_evidence_valid && !self.prepared_math_evidence.is_empty(),
                );
                self.apply_pipeline(pipeline)?
                    .finalize_exact_standalone(pipeline, split_publication)
            }
            None => self.finalize_exact_standalone(&SvgPipeline::parity(), false),
        }
    }

    fn finalize_exact_standalone(
        self,
        pipeline: &SvgPipeline,
        split_publication: bool,
    ) -> Result<RenderedStandaloneSvg> {
        self.session.checkpoint(OperationPhase::Postprocess)?;
        let origin = (!self.output_mutated).then(|| crate::svg::pipeline::CertifiedSvgOrigin {
            family_id: self.family_id,
            diagram_type: Some(self.metadata.diagram_type),
            diagram_title: self.metadata.title,
            prepared_math_evidence: (self.output_profile != SvgOutputProfile::NativeCompact
                && self.prepared_math_evidence_valid
                && !self.prepared_math_evidence.is_empty())
            .then_some(self.prepared_math_evidence),
        });
        let artifact = StandaloneSvgArtifact::finalize_exact(
            self.svg,
            pipeline,
            Some(self.family_id),
            origin,
            split_publication,
            &self.session,
            self.native_math_fallback_count,
        )?;
        self.session.checkpoint(OperationPhase::Postprocess)?;
        Ok(RenderedStandaloneSvg {
            layout_adaptation: self.layout_adaptation,
            shoal_layout_frame: self.shoal_layout_frame,
            artifact,
            family_id: self.family_id,
            output_mutated: self.output_mutated,
            session: self.session,
        })
    }

    fn output_metadata(&self) -> Result<SvgPostprocessMetadata> {
        let metadata = SvgPostprocessMetadata::from_svg_with_execution(
            &self.svg,
            SvgPostprocessExecution::new(&self.session),
        )?;
        Ok(metadata
            .with_family_id(self.family_id())
            .with_diagram_type(self.metadata.diagram_type.clone())
            .with_optional_diagram_title(self.metadata.title.clone()))
    }

    pub fn into_completion(self) -> FamilyRenderCompletion<String> {
        FamilyRenderCompletion {
            layout_adaptation: self.layout_adaptation,
            shoal_layout_frame: self.shoal_layout_frame,
            output: self.svg,
            report: FamilyRenderReport::freeze(self.family_id, self.session, self.output_mutated),
        }
    }
}

/// Renderer-owned family output after the terminal resvg compatibility finalizer.
pub struct RenderedResvgCompatibleSvg {
    layout_adaptation: Option<crate::LayoutAdaptationObservation>,
    shoal_layout_frame: Option<Arc<crate::ShoalLayoutFrame>>,
    svg: ResvgCompatibleSvg,
    family_id: DiagramFamilyId,
    diagram_type: String,
    diagram_title: Option<String>,
    output_mutated: bool,
    session: RenderSession,
}

impl RenderedResvgCompatibleSvg {
    pub fn svg(&self) -> &ResvgCompatibleSvg {
        &self.svg
    }

    pub fn family_kind(&self) -> RenderFamilyKind {
        RenderFamilyKind::from_family_id(self.family_id())
    }

    pub const fn family_id(&self) -> DiagramFamilyId {
        self.family_id
    }

    pub fn into_completion(self) -> FamilyRenderCompletion<ResvgCompatibleSvg> {
        FamilyRenderCompletion {
            layout_adaptation: self.layout_adaptation,
            shoal_layout_frame: self.shoal_layout_frame,
            output: self.svg,
            report: FamilyRenderReport::freeze(self.family_id, self.session, self.output_mutated),
        }
    }

    fn into_standalone(self) -> RenderedStandaloneSvg {
        let origin = (!self.output_mutated).then(|| crate::svg::pipeline::CertifiedSvgOrigin {
            family_id: self.family_id,
            diagram_type: Some(self.diagram_type),
            diagram_title: self.diagram_title,
            prepared_math_evidence: (self.svg.prepared_math_evidence_valid()
                && self.svg.prepared_math_evidence_count() != 0)
                .then(|| self.svg.prepared_math_evidence_lease().clone()),
        });
        RenderedStandaloneSvg {
            layout_adaptation: self.layout_adaptation,
            shoal_layout_frame: self.shoal_layout_frame,
            artifact: StandaloneSvgArtifact::from_resvg_compatible(self.svg, origin),
            family_id: self.family_id,
            output_mutated: self.output_mutated,
            session: self.session,
        }
    }
}

/// Renderer-owned family output paired with the exact standalone SVG terminal artifact.
pub struct RenderedStandaloneSvg {
    layout_adaptation: Option<crate::LayoutAdaptationObservation>,
    shoal_layout_frame: Option<Arc<crate::ShoalLayoutFrame>>,
    artifact: StandaloneSvgArtifact,
    family_id: DiagramFamilyId,
    output_mutated: bool,
    session: RenderSession,
}

impl RenderedStandaloneSvg {
    /// Whether the operation used host-provided text metrics.
    pub fn has_host_measurements(&self) -> bool {
        self.session.has_host_measurements()
    }

    pub fn artifact(&self) -> &StandaloneSvgArtifact {
        &self.artifact
    }

    pub fn family_kind(&self) -> RenderFamilyKind {
        RenderFamilyKind::from_family_id(self.family_id())
    }

    pub const fn family_id(&self) -> DiagramFamilyId {
        self.family_id
    }

    /// Returns the SVG bytes without materializing a completion report.
    pub fn into_string(self) -> String {
        self.artifact.into_string()
    }

    pub fn into_completion(self) -> FamilyRenderCompletion<StandaloneSvgArtifact> {
        FamilyRenderCompletion {
            layout_adaptation: self.layout_adaptation,
            shoal_layout_frame: self.shoal_layout_frame,
            output: self.artifact,
            report: FamilyRenderReport::freeze(self.family_id, self.session, self.output_mutated),
        }
    }
}

impl<'parsed> FamilyRenderArtifact<'parsed> {
    fn graph_placement(&self) -> Option<&crate::layout_frame::GraphPlacement> {
        match &self.family {
            #[cfg(any(feature = "diagram-flowchart", feature = "diagram-swimlane"))]
            BuiltinFamilyArtifact::Flowchart(flow) => Some(&flow.pair.layout().placement),
            #[cfg(all(
                feature = "layout-shoal-flat",
                any(feature = "diagram-flowchart", feature = "diagram-swimlane")
            ))]
            BuiltinFamilyArtifact::Swimlane(flow) => flow
                .pair
                .layout()
                .shoal
                .as_ref()
                .map(|shoal| &shoal.placement),
            #[cfg(all(
                feature = "diagram-swimlane",
                any(feature = "layout-grid", feature = "layout-layered")
            ))]
            BuiltinFamilyArtifact::SwimlaneFlowchart(flow) => Some(&flow.pair.layout().placement),
            #[cfg(feature = "diagram-agentflow")]
            BuiltinFamilyArtifact::Agentflow { flow, .. } => Some(&flow.pair.layout().placement),
            #[cfg(all(feature = "layout-shoal-flat", feature = "diagram-architecture"))]
            BuiltinFamilyArtifact::Architecture(artifact) => {
                artifact.shoal().map(|geometry| geometry.placement())
            }
            #[cfg(all(feature = "layout-shoal-flat", feature = "diagram-c4"))]
            BuiltinFamilyArtifact::C4(artifact) => {
                artifact.shoal().map(|geometry| geometry.placement())
            }
            #[cfg(all(feature = "layout-shoal-flat", feature = "diagram-class"))]
            BuiltinFamilyArtifact::Class(artifact) => artifact.routes().placement(),
            #[cfg(all(feature = "layout-shoal-flat", feature = "diagram-state"))]
            BuiltinFamilyArtifact::State(artifact) => artifact.routes.placement(),
            #[cfg(all(feature = "layout-shoal-flat", feature = "diagram-er"))]
            BuiltinFamilyArtifact::Er(artifact) => artifact.routes().placement(),
            #[cfg(all(feature = "layout-shoal-flat", feature = "diagram-requirement"))]
            BuiltinFamilyArtifact::Requirement(artifact) => artifact
                .pair
                .layout()
                .canonical_routes()
                .map(|routes| &routes.placement),
            #[cfg(all(feature = "layout-shoal-flat", feature = "diagram-usecase"))]
            BuiltinFamilyArtifact::Usecase(pair) => pair
                .layout()
                .canonical_routes()
                .map(|routes| &routes.placement),
            _ => None,
        }
    }

    /// Width observations from the family placement that produced this artifact.
    pub fn layout_adaptation(&self) -> Option<crate::LayoutAdaptationObservation> {
        match &self.family {
            #[cfg(feature = "diagram-kanban")]
            BuiltinFamilyArtifact::Kanban(pair) => {
                pair.layout()
                    .fit_width_observation()
                    .map(|(requested_width, actual_width)| {
                        crate::LayoutAdaptationObservation::fit_width(requested_width, actual_width)
                    })
            }
            #[cfg(feature = "diagram-packet")]
            BuiltinFamilyArtifact::Packet(artifact) => {
                self.context.fit_width.map(|requested_width| {
                    crate::LayoutAdaptationObservation::fit_width(
                        requested_width,
                        artifact.pair().layout().width
                            + 2.0 * native_canvas_padding(self.context.session()),
                    )
                })
            }
            #[cfg(all(feature = "diagram-event-modeling", feature = "layout-shoal-flat"))]
            BuiltinFamilyArtifact::EventModeling(artifact) => {
                self.context.fit_width.map(|requested_width| {
                    crate::LayoutAdaptationObservation::fit_width(
                        requested_width,
                        artifact.pair.layout().total_width
                            + 2.0 * native_canvas_padding(self.context.session()),
                    )
                })
            }
            #[cfg(all(feature = "diagram-mindmap", feature = "layout-shoal"))]
            BuiltinFamilyArtifact::Mindmap(pair) => self.context.fit_width.map(|requested_width| {
                let content_width = pair
                    .layout()
                    .layout()
                    .bounds
                    .as_ref()
                    .map_or(0.0, |bounds| (bounds.max_x - bounds.min_x).max(0.0));
                crate::LayoutAdaptationObservation::fit_width(
                    requested_width,
                    content_width
                        + 2.0
                            * (pair.layout().viewport_padding()
                                + native_canvas_padding(self.context.session())),
                )
            }),
            _ => self.graph_placement().and_then(|layout| layout.adaptation),
        }
    }

    fn new(
        parsed: &'parsed PresentationDiagram,
        family: BuiltinFamilyArtifact<'parsed>,
        context: FamilyRenderContext,
    ) -> Result<Self> {
        let actual_family = family.family_id();
        let expected_family = context.family_id();
        if actual_family != expected_family {
            return Err(Error::InvalidModel {
                message: format!(
                    "planned render family {expected_family} produced {actual_family} artifact"
                ),
            });
        }

        Ok(Self {
            metadata: parsed.metadata(),
            output_context: parsed.render_context(),
            family,
            required_capabilities: Vec::new(),
            context,
        })
    }

    pub fn metadata(&self) -> &PresentationMetadata {
        self.context
            .projected_metadata
            .as_deref()
            .unwrap_or(self.metadata)
    }

    fn paint_metadata(&self) -> &PresentationMetadata {
        #[cfg(feature = "diagram-agentflow")]
        if let BuiltinFamilyArtifact::Agentflow {
            projected_metadata, ..
        } = &self.family
        {
            return projected_metadata;
        }
        self.context.render_metadata(self.metadata)
    }

    pub fn family_kind(&self) -> RenderFamilyKind {
        RenderFamilyKind::from_family_id(self.family_id())
    }

    pub fn family_id(&self) -> DiagramFamilyId {
        self.family.family_id()
    }

    pub fn gantt_time_axis_diagnostics(&self) -> Option<GanttTimeAxisDiagnostics> {
        match &self.family {
            #[cfg(feature = "diagram-gantt")]
            BuiltinFamilyArtifact::Gantt(artifact) => {
                GanttTimeAxisDiagnostics::from_layout(artifact.pair().layout())
            }
            _ => None,
        }
    }

    /// Projects the versioned geometry of this prepared layout.
    pub fn layout_geometry_json(&self) -> Result<ManagedJson> {
        self.context.session().checkpoint(OperationPhase::Emit)?;
        let geometry = ManagedJson::from(serde_json::to_value(self.layout_geometry_projection()?)?);
        self.context.session().checkpoint(OperationPhase::Emit)?;
        Ok(geometry)
    }

    /// Writes the versioned geometry of this prepared layout as one JSON value.
    ///
    /// Output admission and cancellation remain active during serialization. No bytes are
    /// published until the complete document is ready. Only an I/O failure during publication
    /// can leave partial output in the caller's writer.
    pub fn write_layout_geometry_json(
        &self,
        mut writer: impl std::io::Write,
        pretty: bool,
    ) -> Result<()> {
        let projection = self.layout_geometry_projection()?;
        self.context.session().checkpoint(OperationPhase::Emit)?;
        crate::model::write_layout_projection_json(
            &projection,
            &mut writer,
            self.context.session().work_meter(),
            pretty,
        )
    }

    fn layout_geometry_projection(&self) -> Result<LayoutGeometryProjection<'_>> {
        Ok(LayoutGeometryProjection {
            schema_version: 1,
            family_id: self.family_id(),
            diagram_type: &self.metadata.diagram_type,
            layout_adaptation: self.layout_adaptation(),
            layout: self.family.layout_projection()?,
        })
    }

    /// Projects the full semantic/layout snapshot from this artifact's paired family owners.
    ///
    /// Callers cannot inject an unrelated semantic payload into the envelope.
    ///
    /// ```compile_fail,E0599
    /// fn inject(
    ///     artifact: &merman_render::family::FamilyRenderArtifact,
    ///     semantic: merman_model::ManagedJson,
    /// ) {
    ///     let _ = artifact.layout_json_with_compatibility_json(semantic);
    /// }
    /// ```
    pub fn layout_json(&self) -> Result<ManagedJson> {
        self.context.session().checkpoint(OperationPhase::Emit)?;
        let semantic = self.family.compatibility_json(
            self.metadata,
            self.output_context,
            self.context.session().work_meter().control(),
        )?;
        self.assemble_layout_json(semantic)
    }

    fn assemble_layout_json(&self, semantic: ManagedJson) -> Result<ManagedJson> {
        let layout = serde_json::to_value(self.family.layout_projection()?)?;

        let mut metadata = serde_json::Map::new();
        metadata.insert(
            "diagram_type".to_string(),
            serde_json::Value::String(self.metadata.diagram_type.clone()),
        );
        metadata.insert(
            "title".to_string(),
            self.metadata
                .title
                .as_ref()
                .map_or(serde_json::Value::Null, |title| {
                    serde_json::Value::String(title.clone())
                }),
        );
        metadata.insert(
            "config".to_string(),
            self.metadata
                .config
                .to_managed_json()
                .into_unmanaged_value(),
        );
        metadata.insert(
            "effective_config".to_string(),
            self.metadata
                .effective_config
                .as_config()
                .to_managed_json()
                .into_unmanaged_value(),
        );

        if let Some(observation) = self.layout_adaptation() {
            metadata.insert(
                "layout_adaptation".to_owned(),
                serde_json::to_value(observation)?,
            );
        }
        let mut projection = serde_json::Map::new();
        projection.insert("meta".to_string(), serde_json::Value::Object(metadata));
        projection.insert("semantic".to_string(), semantic.into_unmanaged_value());
        projection.insert("layout".to_string(), layout);
        let projection = ManagedJson::from(serde_json::Value::Object(projection));
        self.context.session().checkpoint(OperationPhase::Emit)?;
        Ok(projection)
    }

    /// Returns occurrence-ordered edge paint geometry without serializing SVG.
    ///
    /// Points refine the layout routes with endpoint clipping and line hops. Labels use the
    /// same prepared positioning decisions as SVG; no SVG byte budget is consumed.
    pub fn edge_geometry_json(self) -> Result<Vec<crate::model::EdgePaintGeometry>> {
        self.context.session().checkpoint(OperationPhase::Layout)?;
        if self.context.session().portability_requirement()
            == ThemePortabilityRequirement::RequirePortable
        {
            return Err(Error::PortabilityUnavailableForTarget {
                target: "edge-geometry-json",
            });
        }
        let geometry = crate::svg::edge_geometry_family_artifact(
            &self.family,
            self.paint_metadata(),
            self.context.execution(),
        )?;
        self.context.session().checkpoint(OperationPhase::Emit)?;
        Ok(geometry)
    }

    /// Exports the compact scene for this prepared family using the session's operation meter.
    #[cfg(feature = "native-compact")]
    pub fn render_draw_list(
        &self,
        options: &SvgRenderOptions,
    ) -> Result<crate::draw_list::DrawList> {
        self.render_draw_list_with_options(options, &crate::draw_list::DrawListOptions::default())
    }

    /// Exports the compact scene with optional marker expansion.
    #[cfg(feature = "native-compact")]
    pub fn render_draw_list_with_options(
        &self,
        options: &SvgRenderOptions,
        draw_list_options: &crate::draw_list::DrawListOptions,
    ) -> Result<crate::draw_list::DrawList> {
        self.with_draw_list_scene(options, |scene, layers, meter| {
            crate::draw_list::DrawList::from_paint_scene_with_options(
                self.family_id().as_str(),
                scene,
                layers,
                draw_list_options,
                meter,
            )
        })
    }

    /// Exports the compact scene directly as DrawListBin v1 using the session's operation meter.
    #[cfg(feature = "native-compact")]
    pub fn render_draw_list_binary(&self, options: &SvgRenderOptions) -> Result<Vec<u8>> {
        self.render_draw_list_binary_with_options(
            options,
            &crate::draw_list::DrawListOptions::default(),
        )
    }

    /// Exports the compact scene directly as DrawListBin v1 with optional marker expansion.
    ///
    /// When `draw_list_options.expand_markers` is `false`, this streams straight from the borrowed
    /// paint scene without allocating an owned intermediate [`crate::draw_list::DrawList`].
    #[cfg(feature = "native-compact")]
    pub fn render_draw_list_binary_with_options(
        &self,
        options: &SvgRenderOptions,
        draw_list_options: &crate::draw_list::DrawListOptions,
    ) -> Result<Vec<u8>> {
        self.with_draw_list_scene(options, |scene, layers, meter| {
            crate::draw_list::encode_paint_scene_binary(
                self.family_id().as_str(),
                scene,
                layers,
                draw_list_options,
                meter,
            )
        })
    }

    #[cfg(feature = "native-compact")]
    fn with_draw_list_scene<T>(
        &self,
        options: &SvgRenderOptions,
        visit: impl FnOnce(
            &compact_paint::PaintScene<'_>,
            compact_paint::SceneEdgeLayers<'_>,
            &crate::resources::OperationWorkMeter,
        ) -> Result<T>,
    ) -> Result<T> {
        let session = self.context.session();
        session.checkpoint(OperationPhase::Emit)?;
        if session.portability_requirement() == ThemePortabilityRequirement::RequirePortable {
            return Err(Error::PortabilityUnavailableForTarget {
                target: "draw-list",
            });
        }
        validate_svg_output_profile(
            SvgOutputProfile::NativeCompact,
            Some(self.family_id()),
            None,
        )?;
        let options = crate::svg::normalize_svg_render_options(options, session)?;
        let debug = SvgDebugOptions::default();
        crate::svg::with_native_compact_family_scene(
            &self.family,
            self.paint_metadata(),
            self.context.execution(),
            &options,
            &debug,
            true,
            |scene, layers, _| visit(scene, layers, session.work_meter()),
        )
    }

    /// Projects terminal paint from the same artifact used for the legacy SVG fallback.
    #[cfg(feature = "native-compact")]
    #[doc(hidden)]
    pub fn with_compact_export_scene<T>(
        &self,
        options: &SvgRenderOptions,
        debug: &SvgDebugOptions,
        visit: impl FnOnce(
            &compact_paint::PaintScene<'_>,
            compact_paint::SceneEdgeLayers<'_>,
            &str,
            &RenderSession,
        ) -> Result<Option<T>>,
    ) -> Result<Option<CompactExportCompletion<T>>> {
        let session = self.context.session();
        session.checkpoint(OperationPhase::Emit)?;
        // Prepared math still requires the legacy terminal occurrence proof.
        if !self.family.prepared_math_evidence().is_empty() {
            return Ok(None);
        }
        let result = validate_svg_output_profile(
            SvgOutputProfile::NativeCompact,
            Some(self.family_id()),
            None,
        )
        .and_then(|()| {
            let options = crate::svg::normalize_svg_render_options(options, session)?;
            crate::svg::with_native_compact_family_scene(
                &self.family,
                self.paint_metadata(),
                self.context.execution(),
                &options,
                debug,
                false,
                |scene, layers, id| {
                    visit(scene, layers, id.semantic_str(), session)
                        .map(|output| output.map(|output| (output, scene.viewport.view_box.width)))
                },
            )
        });
        let (output, width) = match result {
            Ok(Some(output)) => output,
            Ok(None) | Err(Error::UnsupportedSvgOutputProfile { .. }) => return Ok(None),
            Err(error) => return Err(error),
        };
        let layout_adaptation = self.layout_adaptation().map(|observation| {
            crate::LayoutAdaptationObservation::fit_width(
                observation.requested_width(),
                compact_paint::canonicalize_number(width),
            )
        });
        let shoal_layout_frame = self
            .graph_placement()
            .and_then(|layout| layout.frame.clone());
        Ok(Some(FamilyRenderCompletion {
            layout_adaptation,
            shoal_layout_frame,
            output: (output, self.required_capabilities.clone()),
            report: FamilyRenderReport {
                family_id: self.family_id(),
                session: session.report(),
                output_mutated: false,
            },
        }))
    }

    pub fn render_svg(
        self,
        options: &SvgRenderOptions,
        debug: &SvgDebugOptions,
    ) -> Result<RenderedFamilySvg> {
        self.render_svg_for_target(
            options,
            debug,
            None,
            crate::svg::SvgGeneration::Full,
            SvgOutputProfile::MermaidV12Parity,
        )
    }

    #[doc(hidden)]
    pub fn render_svg_for_target(
        self,
        options: &SvgRenderOptions,
        debug: &SvgDebugOptions,
        pipeline: Option<&SvgPipeline>,
        default_generation: crate::svg::SvgGeneration,
        output_profile: SvgOutputProfile,
    ) -> Result<RenderedFamilySvg> {
        self.render_svg_for_target_with_fallback(
            options,
            debug,
            pipeline,
            default_generation,
            output_profile,
            false,
        )
    }

    /// Attempts compact SVG and optionally falls back on the same prepared family and session.
    #[doc(hidden)]
    pub fn render_svg_for_target_with_fallback(
        self,
        options: &SvgRenderOptions,
        debug: &SvgDebugOptions,
        pipeline: Option<&SvgPipeline>,
        default_generation: crate::svg::SvgGeneration,
        mut output_profile: SvgOutputProfile,
        allow_fallback: bool,
    ) -> Result<RenderedFamilySvg> {
        #[cfg(feature = "benchmark-stages")]
        let _stage =
            merman_model::benchmark_stages::enter(merman_model::benchmark_stages::Stage::SvgEmit);
        self.context.session().checkpoint(OperationPhase::Emit)?;
        validate_svg_output_profile(output_profile, Some(self.family_id()), pipeline)?;
        let generation = pipeline.map_or(default_generation, |pipeline| {
            pipeline.generation_for(self.family_id(), default_generation)
        });
        let trace_stage = debug.flowchart_edge_trace().map(|(edge_id, destination)| {
            let staging = FlowchartEdgeTraceCollector::default();
            let staged_debug = debug
                .clone()
                .with_flowchart_edge_trace(edge_id.to_owned(), staging.clone());
            (destination.clone(), staging, staged_debug)
        });
        let render_debug = trace_stage
            .as_ref()
            .map_or(debug, |(_, _, staged_debug)| staged_debug);
        if self.context.session().portability_requirement()
            == ThemePortabilityRequirement::RequirePortable
            && let Some(theme) = self.context.session().native_theme()
            && let Some(message) =
                crate::theme::unsupported_features(theme.resolved(), self.family_id()).next()
        {
            return Err(Error::UnsupportedNativeThemeFeature {
                family_id: self.family_id(),
                message,
            });
        }
        let draft =
            render_family_artifact_svg(&self, options, render_debug, generation, output_profile);
        let (svg, output_mutated, viewport_width) = match draft {
            Err(Error::UnsupportedSvgOutputProfile { .. })
                if allow_fallback && output_profile == SvgOutputProfile::NativeCompact =>
            {
                self.context.session().checkpoint(OperationPhase::Emit)?;
                output_profile = SvgOutputProfile::MermaidV12Parity;
                render_family_artifact_svg(
                    &self,
                    options,
                    render_debug,
                    generation,
                    output_profile,
                )?
            }
            result => result?,
        };
        admit_rendered_svg_output(self.context.session(), &svg)?;
        let layout_adaptation = self.layout_adaptation();
        let layout_adaptation = match (self.family_id(), layout_adaptation, viewport_width) {
            #[cfg(any(feature = "diagram-kanban", feature = "diagram-packet"))]
            (DiagramFamilyId::KANBAN | DiagramFamilyId::PACKET, Some(observation), Some(width)) => {
                Some(crate::LayoutAdaptationObservation::fit_width(
                    observation.requested_width(),
                    width,
                ))
            }
            #[cfg(feature = "layout-shoal-flat")]
            (
                DiagramFamilyId::CLASS
                | DiagramFamilyId::ER
                | DiagramFamilyId::USECASE
                | DiagramFamilyId::STATE
                | DiagramFamilyId::C4
                | DiagramFamilyId::ARCHITECTURE
                | DiagramFamilyId::FLOWCHART
                | DiagramFamilyId::AGENTFLOW
                | DiagramFamilyId::REQUIREMENT,
                Some(observation),
                Some(width),
            ) => Some(crate::LayoutAdaptationObservation::fit_width(
                observation.requested_width(),
                width,
            )),
            _ => layout_adaptation,
        };
        let shoal_layout_frame = self
            .graph_placement()
            .and_then(|layout| layout.frame.clone());
        let prepared_math_evidence = self.family.prepared_math_evidence();
        self.context.session().checkpoint(OperationPhase::Emit)?;
        let family_id = self.family_id();

        if let Some((destination, staging, _)) = trace_stage {
            for trace in staging.drain() {
                destination.record(trace);
            }
        }

        Ok(RenderedFamilySvg {
            layout_adaptation,
            shoal_layout_frame,
            svg,
            output_profile,
            prepared_math_evidence,
            prepared_math_evidence_valid: true,
            native_math_fallback_count: 0,
            family_id,
            output_mutated,
            metadata: self.metadata().clone(),
            required_capabilities: self.required_capabilities,
            session: self.context.session,
        })
    }
}

fn admit_rendered_svg_output(session: &RenderSession, svg: &str) -> Result<()> {
    // Termination wins over the final output ceiling when both become observable during emit.
    session.checkpoint(OperationPhase::Emit)?;
    session.work_meter().preflight_svg_byte_count(
        svg.len(),
        ResourceLimitPhase::SvgOutput,
        OperationPhase::Emit,
    )?;
    Ok(())
}

#[cfg(all(
    not(feature = "rough-svg"),
    feature = "layout-shoal-flat",
    any(
        feature = "diagram-c4",
        feature = "diagram-class",
        feature = "diagram-architecture",
        feature = "diagram-usecase",
        feature = "diagram-state",
        feature = "diagram-er",
        feature = "diagram-requirement"
    )
))]
pub(crate) use merman_render_core::missing_rough_svg_capability as missing_rough_svg;

#[inline(never)]
fn render_family_artifact_svg(
    artifact: &FamilyRenderArtifact,
    request: &SvgRenderOptions,
    debug: &SvgDebugOptions,
    generation: crate::svg::SvgGeneration,
    output_profile: SvgOutputProfile,
) -> Result<(String, bool, Option<f64>)> {
    let session = artifact.context.session();
    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    let options = crate::svg::normalize_svg_render_options(request, session)?;
    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    let execution = artifact.context.execution();
    #[cfg(any(feature = "native-compact", feature = "parity-svg"))]
    let metadata = artifact.paint_metadata();
    if output_profile == SvgOutputProfile::NativeCompact {
        #[cfg(feature = "native-compact")]
        return crate::svg::render_native_compact_family_artifact(
            &artifact.family,
            metadata,
            execution,
            &options,
            debug,
        )
        .map(|(svg, width)| (svg, false, Some(width)));
        #[cfg(not(feature = "native-compact"))]
        return Err(compact_family_unavailable());
    }
    #[cfg(feature = "parity-svg")]
    if session.supports_capability(RenderCapability::ParitySvg) {
        #[cfg(all(
            feature = "diagram-architecture",
            any(feature = "layout-cytoscape", feature = "layout-shoal-flat")
        ))]
        if let BuiltinFamilyArtifact::Architecture(architecture) = &artifact.family {
            return crate::svg::render_architecture_family_artifact(
                architecture,
                metadata,
                execution,
                &options,
                debug,
            );
        }
        return crate::svg::render_builtin_family_artifact(
            &artifact.family,
            metadata,
            execution,
            &options,
            debug,
            generation,
        );
    }
    #[cfg(not(feature = "parity-svg"))]
    let _ = (session, request, debug, generation);
    Err(Error::MissingCapability {
        capability: RenderCapability::ParitySvg,
        diagram_type: artifact.family_id().as_str().to_owned(),
    })
}

#[cfg(feature = "diagram-agentflow")]
fn project_agentflow_flowchart_config(
    config: &merman_model::presentation::PresentationConfig,
    backend: GraphLayoutBackend,
    control: &merman_model::OperationControl,
) -> Result<merman_model::presentation::PresentationConfig> {
    let uses_family_spacing = matches!(
        backend,
        GraphLayoutBackend::Dagre | GraphLayoutBackend::Shoal | GraphLayoutBackend::Layered
    );
    merman_render_flow::layout_config::project_agentflow_flowchart_config(
        config,
        uses_family_spacing,
        control,
    )?
    .map_err(Error::from)
}

/// Prepares one family-owned typed semantic model for layout and SVG rendering.
///
/// Compatibility JSON is deliberately not accepted by this interface:
///
/// ```compile_fail
/// use merman_render::{LayoutOptions, environment::RenderEnvironment};
///
/// let session = RenderEnvironment::deterministic().begin_session().unwrap();
/// let raw_json = serde_json::json!({ "type": "flowchart-v2" });
/// let _ = merman_render::family::prepare(raw_json, &LayoutOptions::default(), session);
/// ```
///
/// Family semantic/layout pairing is private and therefore cannot be assembled independently:
///
/// ```compile_fail
/// use merman_render::family::FamilyPair;
/// ```
pub fn prepare<'parsed>(
    parsed: &'parsed PresentationDiagram,
    options: &LayoutOptions,
    session: RenderSession,
) -> Result<FamilyRenderArtifact<'parsed>> {
    prepare_for(parsed, options, session, FamilyPreparation::Render)
}

/// Prepares a rendering with operation-local defaults while borrowing the original semantic model.
#[doc(hidden)]
pub fn prepare_with_config<'parsed>(
    parsed: &'parsed PresentationDiagram,
    options: &LayoutOptions,
    session: RenderSession,
    config: Option<merman_model::presentation::PresentationConfig>,
) -> Result<FamilyRenderArtifact<'parsed>> {
    prepare_for_with_config(parsed, options, session, FamilyPreparation::Render, config)
}

/// Prepared geometry and its semantic projection. It cannot be used to emit SVG.
#[doc(hidden)]
pub struct FamilyLayoutArtifact<'parsed>(FamilyRenderArtifact<'parsed>);

impl FamilyLayoutArtifact<'_> {
    pub fn gantt_time_axis_diagnostics(&self) -> Option<GanttTimeAxisDiagnostics> {
        self.0.gantt_time_axis_diagnostics()
    }

    pub fn layout_json(&self) -> Result<ManagedJson> {
        self.0.layout_json()
    }

    pub fn layout_geometry_json(&self) -> Result<ManagedJson> {
        self.0.layout_geometry_json()
    }

    pub fn write_layout_geometry_json(
        &self,
        writer: impl std::io::Write,
        pretty: bool,
    ) -> Result<()> {
        self.0.write_layout_geometry_json(writer, pretty)
    }
}

#[doc(hidden)]
pub fn prepare_layout<'parsed>(
    parsed: &'parsed PresentationDiagram,
    options: &LayoutOptions,
    session: RenderSession,
) -> Result<FamilyLayoutArtifact<'parsed>> {
    prepare_for(parsed, options, session, FamilyPreparation::Layout).map(FamilyLayoutArtifact)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FamilyPreparation {
    Render,
    Layout,
    #[cfg(all(test, feature = "all-diagrams"))]
    RenderWithoutFlowchartSvgLabels,
}

fn prepare_for<'parsed>(
    parsed: &'parsed PresentationDiagram,
    options: &LayoutOptions,
    session: RenderSession,
    preparation: FamilyPreparation,
) -> Result<FamilyRenderArtifact<'parsed>> {
    prepare_for_with_config(parsed, options, session, preparation, None)
}

fn prepare_for_with_config<'parsed>(
    parsed: &'parsed PresentationDiagram,
    options: &LayoutOptions,
    session: RenderSession,
    preparation: FamilyPreparation,
    config: Option<merman_model::presentation::PresentationConfig>,
) -> Result<FamilyRenderArtifact<'parsed>> {
    let effective = config
        .as_ref()
        .unwrap_or(&parsed.metadata().effective_config);
    if crate::requests_rough_rendering(
        effective.get_str("look"),
        effective.get_str("theme"),
        session
            .native_theme()
            .is_some_and(|theme| crate::config::is_sketch_edge(theme.resolved().form().edge_style)),
    ) && !session.supports_capability(RenderCapability::RoughSvg)
    {
        return Err(crate::missing_rough_svg_capability(
            &parsed.metadata().diagram_type,
        ));
    }
    let (plan, adaptation) =
        capability::plan_render_request_with_config(parsed, Some(options), &session, effective)?;
    plan.ensure_available()?;
    let resolved;
    let options = if adaptation == options.adaptation {
        options
    } else {
        resolved = options.clone().with_adaptation(adaptation);
        &resolved
    };
    let required_capabilities = plan.required_capabilities().to_vec();
    let expected_family = plan.family_id();
    // Family adapter setup and projection surround the narrower kernel and measurement scopes.
    #[cfg(feature = "benchmark-stages")]
    let _stage =
        merman_model::benchmark_stages::enter(merman_model::benchmark_stages::Stage::LayoutPrepare);
    let mut context = FamilyRenderContext::resolve(session, expected_family, plan.backend());
    context.projected_metadata = config.map(|effective_config| {
        Box::new(PresentationMetadata {
            effective_config,
            ..parsed.metadata().clone()
        })
    });
    context.fit_width =
        (adaptation == crate::LayoutAdaptation::FitWidth).then_some(options.container_width);
    #[cfg(feature = "layout-shoal-flat")]
    if plan.backend() == GraphLayoutBackend::Shoal
        && matches!(
            expected_family,
            DiagramFamilyId::AGENTFLOW
                | DiagramFamilyId::CLASS
                | DiagramFamilyId::ER
                | DiagramFamilyId::FLOWCHART
                | DiagramFamilyId::STATE
                | DiagramFamilyId::SWIMLANE
        )
    {
        context.session.use_shoal_text_widths();
    }
    if let Some(theme) = context.session().native_theme() {
        let metadata = context.render_metadata(parsed.metadata());
        let control = context.session().work_meter().control();
        if let Some(effective_config) =
            theme.render_config_for(&metadata.effective_config, expected_family, control)?
        {
            context.native_metadata = Some(Box::new(PresentationMetadata {
                effective_config,
                ..metadata.clone()
            }));
        }
    }
    // Keep the heterogeneous router's debug-build caller slots out of the Dagre and FCoSE
    // preparation chains. Share the completion path so each route needs only one artifact slot.
    let mut artifact = match expected_family {
        #[cfg(feature = "diagram-class")]
        DiagramFamilyId::CLASS => preparation::prepare_class_render(parsed, options, context),
        #[cfg(all(
            feature = "diagram-architecture",
            any(feature = "layout-cytoscape", feature = "layout-shoal-flat")
        ))]
        DiagramFamilyId::ARCHITECTURE => {
            preparation::prepare_architecture_render(parsed, options, context)
        }
        _ => preparation::prepare_non_class_render(parsed, options, context, preparation),
    }?;
    artifact.required_capabilities = required_capabilities;
    artifact
        .context
        .session()
        .checkpoint(OperationPhase::Layout)?;
    Ok(artifact)
}

#[cfg(all(
    test,
    feature = "diagram-flowchart",
    any(
        feature = "layout-dagre",
        feature = "layout-elk",
        feature = "layout-shoal-flat"
    )
))]
mod flowchart_layout_tests;

#[cfg(all(test, feature = "diagram-flowchart", feature = "layout-grid"))]
mod grid_tests;

#[cfg(all(test, feature = "diagram-flowchart", feature = "layout-layered"))]
mod layered_tests;

#[cfg(all(test, feature = "all-diagrams"))]
mod tests;
