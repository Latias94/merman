use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::info::InfoDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_info_model(model, options, &ctx.execution).map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::info::InfoDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::BudgetedTextDocument;
use merman_model::OperationPhase;
use merman_model::families::info::InfoDiagramModel;

pub(super) fn render_info_diagram(
    model: &InfoDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    execution.rebind_resource_context(document.resources_mut(), OperationPhase::Emit);
    execution.checkpoint(OperationPhase::Emit)?;
    document.resources_mut().charge_layout_work(1)?;

    document.push_line_with(|line| {
        line.push_str("info showInfo=")?;
        line.push_str(if model.show_info { "true" } else { "false" })
    })?;

    document.finish_with_execution(execution)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;

    #[test]
    fn renders_info_show_info_flag() {
        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();

        let shown = render_info_diagram(
            &InfoDiagramModel { show_info: true },
            &options,
            AsciiExecution::for_test(&policy),
        )
        .expect("info diagram with show_info=true should render");
        assert_eq!(shown, "info showInfo=true");

        let hidden = render_info_diagram(
            &InfoDiagramModel::default(),
            &options,
            AsciiExecution::for_test(&policy),
        )
        .expect("info diagram with show_info=false should render");
        assert_eq!(hidden, "info showInfo=false");
    }
}
