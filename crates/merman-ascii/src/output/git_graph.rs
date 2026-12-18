//! Source-index identities and complete GitGraph records, including detached models.

use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub(crate) fn render_primary(
    model: &merman_model::families::git_graph::GitGraphDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    super::retained::render_git_graph(model, options, ctx.source, ctx.execution)
}

pub(crate) fn render_fallback(
    _model: &merman_model::families::git_graph::GitGraphDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use super::record::{RecordWriter, SemanticRecordWriter, write_plain_record};
use super::{AsciiDiagram, Result};
use crate::AsciiSourceContext;

pub(super) fn write_if_git_graph(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    lines: &mut SemanticRecordWriter<'_>,
) -> Result<bool> {
    let AsciiDiagram::GitGraph(model) = model else {
        return Ok(false);
    };
    lines.admit_node(0)?;
    lines.push("GitGraph records")?;
    write_plain_record(
        "Keys: C1..Cn and B1..Bn follow model order. Parent lists retain literal IDs and order; a cherry-pick's second entry is its source, not ancestry.",
        lines,
    )?;
    for (index, branch) in model.branches.iter().enumerate() {
        lines.admit_node(1)?;
        let mut record = RecordWriter::new(lines)?;
        record.plain(&format!("B{} [branch] name=", index + 1))?;
        record.quoted(&branch.name)?;
        record.finish()?;
    }
    for (index, commit) in model.commits.iter().enumerate() {
        lines.admit_node(1)?;
        let key = format!("C{}", index + 1);
        let mut record = RecordWriter::new(lines)?;
        record.plain(&key)?;
        record.plain(" [commit] id=")?;
        record.quoted(&commit.id)?;
        record.plain(" branch=")?;
        record.quoted(&commit.branch)?;
        record.plain(" kind=")?;
        record.plain(
            merman_ascii_structured::git_graph_commit_kind(commit.commit_type).unwrap_or("unknown"),
        )?;
        record.plain(" message=")?;
        record.quoted(&commit.message)?;
        record.plain(" tags=[")?;
        for (tag_index, tag) in commit.tags.iter().enumerate() {
            if tag_index > 0 {
                record.plain(", ")?;
            }
            record.quoted(tag)?;
        }
        record.plain("] parents=[")?;
        for (parent_index, parent) in commit.parents.iter().enumerate() {
            if parent_index > 0 {
                record.plain(", ")?;
            }
            record.quoted(parent)?;
        }
        record.plain("]")?;
        if commit.commit_type == 4
            && let Some(parent_source) = commit.parents.get(1)
        {
            record.plain(" cherry-picked from=")?;
            record.quoted(parent_source)?;
        }
        record.finish()?;
        lines.details(&key, |details| {
            details.field_opt_bool_some("customId", commit.custom_id)?;
            details.field_opt_int_some("customType", commit.custom_type)?;
            details.field_int("seq", commit.seq)?;
            details.field_int("type", commit.commit_type)
        })?;
    }
    lines.details("gitGraph", |details| {
        details.field_opt_str("accDescr", model.acc_descr.as_deref())?;
        details.field_opt_str("accTitle", model.acc_title.as_deref())?;
        details.field_str("currentBranch", &model.current_branch)?;
        details.field_str("direction", &model.direction)?;
        details.field_source_config(source, false)?;
        details.field_source_title(source, false)?;
        details.field_opt_str("title", model.title.as_deref())?;
        details.field_str("type", &model.diagram_type)?;
        if !model.warning_facts.is_empty() {
            details.field_json("warningFacts", &model.warning_facts)?;
        }
        Ok(())
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::AsciiError;
    use crate::operation::AsciiExecution;
    use crate::{AsciiColorMode, AsciiRenderOptions, AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_model::families::git_graph::{GitGraphBranch, GitGraphCommit, GitGraphDiagramModel};

    #[test]
    fn primary_peak_admits_retained_tracks_and_records_for_every_encoding() {
        let data = GitGraphDiagramModel {
            diagram_type: "gitGraph".into(),
            commits: vec![GitGraphCommit {
                id: "root".into(),
                message: "x".repeat(8192),
                seq: 0,
                commit_type: 0,
                tags: Vec::new(),
                parents: Vec::new(),
                branch: "main".into(),
                custom_type: None,
                custom_id: Some(false),
            }],
            branches: vec![GitGraphBranch {
                name: "main".into(),
            }],
            current_branch: "main".into(),
            direction: "LR".into(),
            title: None,
            acc_title: None,
            acc_descr: None,
            warning_facts: Vec::new(),
        };
        let config = merman_model::MermaidConfig::empty_object();
        let model = AsciiDiagram::GitGraph(&data);
        let source = AsciiSourceContext {
            diagram_type: "gitGraph",
            config: &config,
            semantic_config: &config,
            title: None,
        };
        let unbounded = AsciiResourcePolicy::unbounded();
        let topology = "retained tracks";
        let baseline = super::super::retained::render_primary(
            &model,
            source,
            &AsciiRenderOptions::ascii(),
            AsciiExecution::for_test(&unbounded),
            Some(topology),
        )
        .unwrap();
        let plain_peak = topology.len() + baseline.len();
        for color in [
            AsciiColorMode::Plain,
            AsciiColorMode::Ansi16,
            AsciiColorMode::Html,
        ] {
            let encoded = super::super::retained::render_primary(
                &model,
                source,
                &AsciiRenderOptions::ascii().with_color_mode(color),
                AsciiExecution::for_test(&unbounded),
                Some(topology),
            )
            .unwrap();
            let peak = if color == AsciiColorMode::Html {
                plain_peak.max(topology.len() + baseline.len() + encoded.len())
            } else {
                plain_peak
            };
            for limit in [peak - 1, peak] {
                let policy = unbounded
                    .with_limit(AsciiResourceLimitId::MaxOutputBytes, limit)
                    .unwrap();
                let result = super::super::retained::render_primary(
                    &model,
                    source,
                    &AsciiRenderOptions::ascii().with_color_mode(color),
                    AsciiExecution::for_test(&policy),
                    Some(topology),
                );
                if limit == peak {
                    assert!(result.is_ok(), "{color:?}: {result:?}");
                } else {
                    assert!(
                        matches!(result, Err(AsciiError::ResourceLimitExceeded(details)) if details.limit == AsciiResourceLimitId::MaxOutputBytes),
                        "{color:?}: {result:?}"
                    );
                }
            }
        }
    }
}
