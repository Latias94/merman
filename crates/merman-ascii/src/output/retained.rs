//! Compose spatial tracks and complete records under one retained-output admission.

use super::record::SemanticRecordWriter;
use super::{AsciiDiagram, AsciiError, Result};
use crate::operation::AsciiExecution;
use crate::{AsciiColorMode, AsciiProjection, AsciiRenderOptions, AsciiSourceContext};
use merman_ascii_core::output::RenderedPrimary;
use merman_model::OperationPhase;

#[cfg(feature = "diagram-agentflow")]
pub(crate) fn render_agentflow(
    model: &merman_model::families::agentflow::AgentflowDiagramModel,
    options: &AsciiRenderOptions,
    policy: crate::options::GraphLayoutPolicy,
    source: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> Result<RenderedPrimary> {
    use merman_ascii_graph::{AgentflowOverview, render_agentflow_overview};

    let overview =
        render_agentflow_overview(model, options, policy, source.title.is_some(), execution)?;
    let model = AsciiDiagram::Agentflow(model);
    match overview {
        AgentflowOverview::SpatialOnly(text) => {
            Ok(RenderedPrimary::new(text, AsciiProjection::Diagrammatic))
        }
        AgentflowOverview::SpatialWithRecords(topology) => render_primary_impl(
            &model,
            source,
            options,
            execution,
            Some(&topology),
            true,
            false,
        )
        .map(|text| RenderedPrimary::records(text, AsciiProjection::Diagrammatic)),
        AgentflowOverview::RecordsOnly => {
            render_primary_impl(&model, source, options, execution, None, false, false)
                .map(|text| RenderedPrimary::records(text, AsciiProjection::StructuredText))
        }
    }
}

#[cfg(feature = "diagram-architecture")]
pub(crate) fn render_architecture(
    model: &merman_model::families::architecture::ArchitectureDiagramModel,
    options: &AsciiRenderOptions,
    source: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> Result<RenderedPrimary> {
    let topology = merman_ascii_graph::render_architecture_overview(model, options, execution)?;
    compose_optional_overview(
        &AsciiDiagram::Architecture(model),
        source,
        options,
        execution,
        topology.as_deref(),
        true,
        false,
    )
}

#[cfg(feature = "diagram-c4")]
pub(crate) fn render_c4(
    model: &merman_model::families::c4::C4DiagramModel,
    options: &AsciiRenderOptions,
    source: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> Result<RenderedPrimary> {
    let topology = merman_ascii_graph::render_c4_overview(model, options, execution)?;
    compose_optional_overview(
        &AsciiDiagram::C4(model),
        source,
        options,
        execution,
        topology.as_deref(),
        true,
        false,
    )
}

#[cfg(feature = "diagram-requirement")]
pub(crate) fn render_requirement(
    model: &merman_model::families::requirement::RequirementDiagramModel,
    options: &AsciiRenderOptions,
    policy: crate::options::GraphLayoutPolicy,
    source: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> Result<RenderedPrimary> {
    let topology =
        merman_ascii_graph::render_requirement_overview(model, options, policy, execution)?;
    compose_optional_overview(
        &AsciiDiagram::Requirement(model),
        source,
        options,
        execution,
        topology.as_deref(),
        true,
        false,
    )
}

#[cfg(feature = "diagram-pie")]
pub(crate) fn render_pie(
    model: &merman_model::families::pie::PieDiagramModel,
    options: &AsciiRenderOptions,
    source: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> Result<RenderedPrimary> {
    let (topology, projection) =
        merman_ascii_structured::render_pie_overview(model, options, source.title, execution)?;
    render_primary_impl(
        &AsciiDiagram::Pie(model),
        source,
        options,
        execution,
        Some(&topology),
        false,
        false,
    )
    .map(|text| RenderedPrimary::records(text, projection))
}

#[cfg(feature = "diagram-zenuml")]
pub(crate) fn render_zenuml(
    model: &merman_model::families::zenuml::ZenumlDiagramModel,
    options: &AsciiRenderOptions,
    source: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> Result<RenderedPrimary> {
    let diagram = AsciiDiagram::Zenuml(model);
    super::preflight_semantic_model(&diagram, source, execution)?;
    let topology = merman_ascii_sequence::render_zenuml_overview(model, options, execution)?;
    compose_optional_overview(
        &diagram,
        source,
        options,
        execution,
        topology.as_deref(),
        true,
        true,
    )
}

#[cfg(feature = "diagram-gantt")]
pub(crate) fn render_gantt(
    model: merman_model::families::gantt::GanttTerminalView<'_>,
    options: &AsciiRenderOptions,
    local_time_zone: &merman_model::time::LocalTimeZone,
    source: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> Result<RenderedPrimary> {
    let diagram = AsciiDiagram::Gantt(model);
    super::preflight_semantic_model(&diagram, source, execution)?;
    let topology =
        merman_ascii_structured::render_gantt_overview(model, options, local_time_zone, execution)?;
    compose_optional_overview(
        &diagram,
        source,
        options,
        execution,
        topology.as_deref(),
        false,
        true,
    )
}

#[cfg(feature = "diagram-git-graph")]
pub(crate) fn render_git_graph(
    model: &merman_model::families::git_graph::GitGraphDiagramModel,
    options: &AsciiRenderOptions,
    source: AsciiSourceContext<'_>,
    execution: AsciiExecution<'_>,
) -> Result<RenderedPrimary> {
    let diagram = AsciiDiagram::GitGraph(model);
    let resources = execution.new_resource_context(OperationPhase::Layout);
    merman_ascii_structured::validate_git_graph_commit_types(&model.commits, &resources)?;
    super::preflight_semantic_model(&diagram, source, execution)?;
    let (topology, projection) = merman_ascii_structured::render_git_graph_overview(
        model,
        options,
        source.semantic_config,
        &resources,
        execution,
    )?;
    render_primary_impl(
        &diagram,
        source,
        options,
        execution,
        Some(&topology),
        false,
        true,
    )
    .map(|text| RenderedPrimary::records(text, projection))
}

#[cfg(any(
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-gantt",
    feature = "diagram-requirement",
    feature = "diagram-zenuml",
))]
fn compose_optional_overview(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
    topology: Option<&str>,
    topology_pre_encoded: bool,
    preflighted: bool,
) -> Result<RenderedPrimary> {
    let projection = if topology.is_some() {
        AsciiProjection::Diagrammatic
    } else {
        AsciiProjection::StructuredText
    };
    render_primary_impl(
        model,
        source,
        options,
        execution,
        topology,
        topology_pre_encoded,
        preflighted,
    )
    .map(|text| RenderedPrimary::records(text, projection))
}

#[cfg(all(
    test,
    any(feature = "diagram-architecture", feature = "diagram-git-graph")
))]
pub(super) fn render_primary(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
    topology: Option<&str>,
) -> Result<String> {
    render_primary_impl(model, source, options, execution, topology, false, false)
}

fn render_primary_impl(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
    topology: Option<&str>,
    topology_pre_encoded: bool,
    preflighted: bool,
) -> Result<String> {
    let topology = topology.filter(|text| !text.is_empty());
    let resources = execution
        .new_resource_context(OperationPhase::Semantic)
        .with_additional_retained_output(topology.map_or(0, str::len))?;
    let serialization = execution.with_render_ledger(&resources);
    if !preflighted {
        super::preflight_semantic_model(model, source, serialization)?;
    }
    let record_width = execution.max_width().unwrap_or(80);
    let mut records =
        SemanticRecordWriter::new(serialization, record_width, options.terminal_width_profile);
    let prepend_encoded_topology =
        topology_pre_encoded && options.color_mode != AsciiColorMode::Plain;
    if let Some(topology) = topology
        && !prepend_encoded_topology
    {
        // Reflowing spatial lines would destroy their topology. Width policy runs later.
        records.max_width = usize::MAX;
        for line in topology.lines() {
            records.push(line)?;
        }
        records.push("")?;
        records.max_width = record_width;
    }
    match model {
        #[cfg(feature = "diagram-agentflow")]
        AsciiDiagram::Agentflow(_) => {
            records.push("Agent workflow records")?;
            super::agentflow::write_if_agentflow(model, source, &mut records)?;
        }
        #[cfg(feature = "diagram-architecture")]
        AsciiDiagram::Architecture(_) => {
            records.push("Architecture records")?;
            super::architecture::write_if_architecture(model, source, &mut records)?;
        }
        #[cfg(feature = "diagram-c4")]
        AsciiDiagram::C4(_) => {
            records.push("C4 records")?;
            super::c4::write_if_c4(model, source, &mut records)?;
        }
        #[cfg(feature = "diagram-requirement")]
        AsciiDiagram::Requirement(_) => {
            records.push("Requirement records")?;
            super::requirement::write_if_requirement(model, source, &mut records)?;
        }
        #[cfg(feature = "diagram-pie")]
        AsciiDiagram::Pie(_) => {
            records.push("Pie data")?;
            super::pie::write_if_pie(model, source, &mut records)?;
        }
        #[cfg(feature = "diagram-zenuml")]
        AsciiDiagram::Zenuml(_) => {
            records.push("ZenUML records")?;
            super::zenuml::write_if_zenuml(model, source, &mut records)?;
        }
        #[cfg(feature = "diagram-gantt")]
        AsciiDiagram::Gantt(_) => {
            records.push("Gantt records")?;
            super::gantt::write_if_gantt(model, source, &mut records)?;
        }
        #[cfg(feature = "diagram-git-graph")]
        AsciiDiagram::GitGraph(_) => {
            super::git_graph::write_if_git_graph(model, source, &mut records)?;
        }
        _ => {
            return Err(AsciiError::UnsupportedFeature {
                diagram_type: "graph",
                feature: "retained reading records",
            });
        }
    }
    let candidate = records.finish().into_text();
    let encoded_records = if options.color_mode == AsciiColorMode::Html {
        crate::safe_text::encode_safe_html_document(
            &candidate,
            &resources
                .scoped()
                .with_operation_phase(OperationPhase::Emit)
                .with_additional_retained_output(candidate.len())?,
        )?
    } else {
        candidate
    };
    if let Some(topology) = topology
        && prepend_encoded_topology
    {
        let trimmed_topology = topology.strip_suffix('\n').unwrap_or(topology);
        let separator = "\n\n";
        let total_bytes = trimmed_topology
            .len()
            .checked_add(separator.len())
            .and_then(|bytes| bytes.checked_add(encoded_records.len()))
            .ok_or_else(|| {
                resources.overflow(crate::resource::AsciiResourceLimitId::MaxOutputBytes)
            })?;
        resources.check(
            crate::resource::AsciiResourceLimitId::MaxOutputBytes,
            total_bytes,
        )?;
        let mut combined = String::new();
        combined
            .try_reserve_exact(total_bytes)
            .map_err(|_| AsciiError::allocation_failed("emit"))?;
        combined.push_str(trimmed_topology);
        combined.push_str(separator);
        combined.push_str(&encoded_records);
        return Ok(combined);
    }
    Ok(encoded_records)
}

#[cfg(all(test, feature = "all-diagrams"))]
mod tests {
    use super::*;
    use crate::{AsciiResourceLimitId, AsciiResourcePolicy};
    use merman_core::SemanticParser;

    #[test]
    fn migrated_families_admit_exact_overview_and_record_peaks_without_json_projection() {
        let policy = AsciiResourcePolicy::unbounded();
        for source in [
            "agentflow-beta\nA[Alpha]@{instruction: run}\n",
            "architecture-beta\nservice a(server)[Gateway]\n",
            "C4Context\nPerson(a, \"Reader\", \"A customer\")\n",
            "requirementDiagram\nrequirement r {\ntext: Complete\n}\n",
            "pie\n\"A\": 1\n",
            "zenuml\nAlice->Bob: Hello\n",
        ] {
            let mut parsed = SemanticParser::new().parse_diagram_sync(source).unwrap();
            match &mut parsed.model {
                merman_model::SemanticDiagramModel::Architecture(model) => {
                    model.title = Some("\u{1}".repeat(16_384));
                }
                merman_model::SemanticDiagramModel::Zenuml(model) => {
                    model.title = Some("\u{1}".repeat(16_384));
                }
                _ => {}
            }
            let metadata = AsciiSourceContext::from(&parsed.metadata);
            let model = crate::output::prepare_model(
                &parsed.model,
                metadata,
                AsciiExecution::for_test(&policy),
            )
            .unwrap();
            let overview = "overview <&>";
            let plain = render_primary(
                &model,
                metadata,
                &AsciiRenderOptions::ascii(),
                AsciiExecution::for_test(&policy),
                Some(overview),
            )
            .unwrap();
            for color in [AsciiColorMode::Plain, AsciiColorMode::Html] {
                let options = AsciiRenderOptions::ascii().with_color_mode(color);
                let encoded = render_primary(
                    &model,
                    metadata,
                    &options,
                    AsciiExecution::for_test(&policy),
                    Some(overview),
                )
                .unwrap();
                let peak = if color == AsciiColorMode::Html {
                    overview.len() + plain.len() + encoded.len()
                } else {
                    overview.len() + plain.len()
                };
                for limit in [peak - 1, peak] {
                    let bounded = policy
                        .with_limit(AsciiResourceLimitId::MaxOutputBytes, limit)
                        .unwrap();
                    let result = render_primary(
                        &model,
                        metadata,
                        &options,
                        AsciiExecution::for_test(&bounded),
                        Some(overview),
                    );
                    if limit == peak {
                        assert_eq!(result.unwrap(), encoded, "{source}");
                    } else {
                        assert!(
                            matches!(result, Err(AsciiError::ResourceLimitExceeded(details))
                            if details.limit == AsciiResourceLimitId::MaxOutputBytes),
                            "{source}"
                        );
                    }
                }
            }
        }
    }
}
