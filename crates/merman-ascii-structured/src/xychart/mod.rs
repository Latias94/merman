use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::xy_chart::XyChartDiagramModel,
    display: XyChartDisplayPolicy,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_xychart_model(
        model,
        display,
        options,
        ctx.policies.layout.xychart,
        &ctx.execution,
    )
    .map(RenderedPrimary::diagrammatic)
}

pub fn render_fallback(
    _model: &merman_model::families::xy_chart::XyChartDiagramModel,
    _display: XyChartDisplayPolicy,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

mod plot;
mod render;

pub(crate) use render::render_xychart_diagram_with_resolved_policy;

use merman_model::families::xy_chart::{XyChartDiagramModel, XyChartDisplayPolicy};

#[derive(Clone, Copy)]
pub(crate) struct XyChartView<'a> {
    semantic: &'a XyChartDiagramModel,
    display: XyChartDisplayPolicy,
}

impl<'a> XyChartView<'a> {
    pub(crate) const fn new(
        semantic: &'a XyChartDiagramModel,
        display: XyChartDisplayPolicy,
    ) -> Self {
        Self { semantic, display }
    }
}

impl std::ops::Deref for XyChartView<'_> {
    type Target = XyChartDiagramModel;

    fn deref(&self) -> &Self::Target {
        self.semantic
    }
}
