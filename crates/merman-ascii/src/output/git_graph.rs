//! GitGraph tracks and reading fallback.

use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub(crate) fn render_primary(
    model: &merman_model::families::git_graph::GitGraphDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    let resources = ctx
        .execution
        .new_resource_context(merman_model::OperationPhase::Layout);
    merman_ascii_structured::validate_git_graph_commit_types(&model.commits, &resources)?;
    super::preflight_semantic_model(&AsciiDiagram::GitGraph(model), ctx.source, ctx.execution)?;
    if !model.commits.is_empty() {
        let (text, projection) = merman_ascii_structured::render_git_graph_overview(
            model,
            options,
            ctx.source.semantic_config,
            &resources,
            ctx.execution,
        )?;
        if projection == crate::AsciiProjection::Diagrammatic {
            return Ok(RenderedPrimary::diagrammatic(text));
        }
    }
    let mut doc = ctx.reading(ctx.execution.max_width().unwrap_or(100))?;
    describe(model, &mut doc)?;
    let mut primary = RenderedPrimary::reading(doc)?;
    if options.color_mode == crate::AsciiColorMode::Html {
        primary.text = crate::safe_text::encode_safe_html_document(&primary.text, &resources)?;
    }
    Ok(primary)
}
use super::AsciiDiagram;
use super::Result;
use merman_model::families::git_graph::GitGraphDiagramModel;
fn describe(
    model: &GitGraphDiagramModel,
    doc: &mut merman_ascii_core::reading::ReadingDoc<'_>,
) -> Result<()> {
    if let Some(title) = &model.title {
        doc.title(title)?;
    }
    for branch in &model.branches {
        doc.line(&format!("Branch {}", branch.name))?;
    }
    for commit in &model.commits {
        let mut text = format!("Commit {}  {}", commit.branch, commit.id);
        for tag in &commit.tags {
            text.push_str(&format!(" [{tag}]"));
        }
        if !commit.message.is_empty() {
            text.push_str("  ");
            text.push_str(&commit.message);
        }
        doc.line(&text)?;
        for (index, parent) in commit.parents.iter().enumerate() {
            let relation = if index == 1 && commit.commit_type == 4 {
                "Cherry-picked from"
            } else {
                "Parent"
            };
            doc.indented(1, &format!("{relation} {parent}"))?;
        }
    }
    Ok(())
}
pub(crate) fn render_fallback(
    model: &GitGraphDiagramModel,
    ctx: FallbackContext<'_>,
) -> Result<String> {
    let mut doc = ctx.reading()?;
    describe(model, &mut doc)?;
    doc.finish()
}
#[cfg(test)]
pub(super) fn write_if_git_graph(
    model: &AsciiDiagram<'_>,
    _source: crate::AsciiSourceContext<'_>,
    lines: &mut super::record::SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::GitGraph(model) = model else {
        return Ok(false);
    };
    for branch in &model.branches {
        lines.push_quoted("Branch", &branch.name)?;
    }
    for commit in &model.commits {
        lines.push_quoted(&commit.branch, &commit.id)?;
        if commit.custom_type.is_some() {
            lines.details(&commit.id, |details| {
                details.field_opt_int_some("customType", commit.custom_type)
            })?;
        }
    }
    Ok(true)
}
