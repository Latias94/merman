//! Compose spatial tracks and complete records under one retained-output admission.

use super::record::SemanticRecordWriter;
use super::{AsciiDiagram, AsciiError, Result};
use crate::operation::AsciiExecution;
use crate::{AsciiColorMode, AsciiRenderOptions, AsciiSourceContext};
use merman_model::OperationPhase;

#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-pie",
    all(test, feature = "diagram-git-graph")
))]
pub(crate) fn render_primary(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
    topology: Option<&str>,
) -> Result<String> {
    render_primary_impl(model, source, options, execution, topology, false, false)
}

/// Composes reading records when the caller has already executed [`super::preflight_semantic_model`].
#[cfg(any(feature = "diagram-gantt", feature = "diagram-git-graph"))]
pub(crate) fn render_primary_preflighted(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
    topology: Option<&str>,
) -> Result<String> {
    render_primary_impl(model, source, options, execution, topology, false, true)
}

/// Composes a topology already encoded in `options.color_mode` (e.g. ANSI SGR or HTML spans)
/// ahead of the structured reading records without double-escaping the topology.
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "diagram-architecture",
    feature = "diagram-c4",
    feature = "diagram-requirement"
))]
pub(crate) fn render_primary_encoded_topology(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
    topology: Option<&str>,
) -> Result<String> {
    render_primary_impl(model, source, options, execution, topology, true, false)
}

/// Composes an already-encoded topology when the caller has already executed
/// [`super::preflight_semantic_model`].
#[cfg(feature = "diagram-zenuml")]
pub(crate) fn render_primary_encoded_topology_preflighted(
    model: &AsciiDiagram<'_>,
    source: AsciiSourceContext<'_>,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
    topology: Option<&str>,
) -> Result<String> {
    render_primary_impl(model, source, options, execution, topology, true, true)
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
            let model = AsciiDiagram::from_semantic(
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
