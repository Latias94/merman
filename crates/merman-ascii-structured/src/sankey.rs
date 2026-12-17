use crate::Result;
use crate::error::AsciiError;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::resource::{AsciiResourceLimitId, AsciiResourceLimitPhase, ResourceContext};
use crate::safe_text::{
    BudgetedTextDocument, BudgetedWrappedText, push_line_list, push_wrapped_field,
};
use merman_model::families::sankey::SankeyDiagramModel;
use merman_model::{ManagedJson, OperationPhase};
use std::io::{self, Write};

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_sankey_diagram(
    model: &SankeyDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    execution.checkpoint(OperationPhase::Layout)?;
    execution.rebind_resource_context(document.resources_mut(), OperationPhase::Emit);

    if model.graph.nodes.is_empty() && model.graph.links.is_empty() {
        document.push_line("sankey empty")?;
        return document.finish_with_execution(execution);
    }

    for _ in &model.graph.nodes {
        execution.checkpoint(OperationPhase::Emit)?;
        document.resources_mut().charge_layout_work(1)?;
    }
    document.push_line_with(|line| {
        push_line_list(
            line,
            "",
            "nodes",
            model.graph.nodes.iter().map(|node| node.id.as_str()),
        )
    })?;

    if !model.graph.links.is_empty() {
        document.push_line("links")?;
        for link in &model.graph.links {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            let compound_value = if link.value.is_array() || link.value.is_object() {
                let resources = document.resources_mut();
                let mut stack = Vec::new();
                resources.charge_layout_work(1)?;
                stack
                    .try_reserve(1)
                    .map_err(|_| layout_allocation_error())?;
                stack.push((&link.value, 0usize));
                let mut estimated_bytes = 0usize;
                while let Some((current, depth)) = stack.pop() {
                    execution.checkpoint(OperationPhase::Emit)?;
                    resources.charge_layout_work(1)?;
                    if let Some(text) = current.as_str() {
                        resources.charge_layout_work(text.len().div_ceil(32))?;
                        estimated_bytes = estimated_bytes
                            .checked_add(text.len())
                            .and_then(|n| n.checked_add(2))
                            .ok_or_else(|| {
                                resources.overflow(AsciiResourceLimitId::MaxOutputBytes)
                            })?;
                        resources.check(AsciiResourceLimitId::MaxOutputBytes, estimated_bytes)?;
                    } else if let Some(items) = current.as_array() {
                        estimated_bytes = estimated_bytes.checked_add(2).ok_or_else(|| {
                            resources.overflow(AsciiResourceLimitId::MaxOutputBytes)
                        })?;
                        resources.check(AsciiResourceLimitId::MaxOutputBytes, estimated_bytes)?;
                        if !items.is_empty() {
                            let child_depth = depth
                                .checked_add(1)
                                .ok_or_else(|| resources.nesting_overflow())?;
                            resources.check_nesting_depth(child_depth)?;
                            for item in items.iter().rev() {
                                execution.checkpoint(OperationPhase::Emit)?;
                                resources.charge_layout_work(1)?;
                                stack
                                    .try_reserve(1)
                                    .map_err(|_| layout_allocation_error())?;
                                stack.push((item, child_depth));
                            }
                        }
                    } else if let Some(entries) = current.as_object() {
                        estimated_bytes = estimated_bytes.checked_add(2).ok_or_else(|| {
                            resources.overflow(AsciiResourceLimitId::MaxOutputBytes)
                        })?;
                        resources.check(AsciiResourceLimitId::MaxOutputBytes, estimated_bytes)?;
                        if !entries.is_empty() {
                            let child_depth = depth
                                .checked_add(1)
                                .ok_or_else(|| resources.nesting_overflow())?;
                            resources.check_nesting_depth(child_depth)?;
                            for (key, item) in entries.iter().rev() {
                                execution.checkpoint(OperationPhase::Emit)?;
                                resources.charge_layout_work(1 + key.len().div_ceil(32))?;
                                estimated_bytes = estimated_bytes
                                    .checked_add(key.len())
                                    .and_then(|n| n.checked_add(3))
                                    .ok_or_else(|| {
                                        resources.overflow(AsciiResourceLimitId::MaxOutputBytes)
                                    })?;
                                resources
                                    .check(AsciiResourceLimitId::MaxOutputBytes, estimated_bytes)?;
                                stack
                                    .try_reserve(1)
                                    .map_err(|_| layout_allocation_error())?;
                                stack.push((item, child_depth));
                            }
                        }
                    }
                }
                let control = execution.cloned_control();
                let cloned = merman_model::json::clone_value_nonrecursive_with_control(
                    &link.value,
                    &control,
                )
                .map_err(AsciiError::Cancelled)?;
                Some(format_managed_json(
                    &ManagedJson::from_value(cloned),
                    resources,
                    execution,
                )?)
            } else {
                None
            };
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "source", &link.source)?;
                    push_wrapped_field(line, " ", "target", &link.target)?;
                    if link.value.is_null() {
                        line.push_str(" value=null")
                    } else if let Some(flag) = link.value.as_bool() {
                        line.push_str(if flag { " value=true" } else { " value=false" })
                    } else if let Some(text) = link.value.as_str() {
                        push_wrapped_field(line, " ", "value", text)
                    } else if let Some(number) = link.value.as_f64() {
                        line.push_str(" value=")?;
                        write_f64(line, number)
                    } else if let Some(number) = link.value.as_number() {
                        line.write_fmt(format_args!(" value={number}"))
                    } else if let Some(json) = compound_value.as_deref() {
                        push_wrapped_field(line, " ", "valueJson", json)
                    } else {
                        Ok(())
                    }
                },
            )?;
        }
    }

    document.finish_with_execution(execution)
}

fn layout_allocation_error() -> AsciiError {
    AsciiError::AllocationFailed {
        phase: AsciiResourceLimitPhase::LayoutWork.as_str(),
    }
}

struct BoundedJsonWriter<'a> {
    bytes: Vec<u8>,
    resources: &'a ResourceContext,
    error: Option<AsciiError>,
}

impl Write for BoundedJsonWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let result = (|| -> Result<()> {
            self.resources.charge_layout_work(buf.len().max(1))?;
            let next_len = self.bytes.len().checked_add(buf.len()).ok_or_else(|| {
                self.resources
                    .overflow(AsciiResourceLimitId::MaxOutputBytes)
            })?;
            self.resources
                .check(AsciiResourceLimitId::MaxOutputBytes, next_len)?;
            self.bytes
                .try_reserve(buf.len())
                .map_err(|_| layout_allocation_error())?;
            self.bytes.extend_from_slice(buf);
            Ok(())
        })();
        match result {
            Ok(()) => Ok(buf.len()),
            Err(error) => {
                self.error = Some(error);
                Err(io::Error::other("bounded JSON write aborted"))
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn format_managed_json(
    value: &ManagedJson,
    resources: &ResourceContext,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let control = execution.cloned_control();
    let mut writer = BoundedJsonWriter {
        bytes: Vec::new(),
        resources,
        error: None,
    };
    match value.write_json_controlled(&mut writer, &control) {
        Ok(Ok(())) => String::from_utf8(writer.bytes).map_err(|_| AsciiError::InvalidOption {
            field: "output",
            message: "invalid UTF-8 in JSON value",
        }),
        Ok(Err(_)) => Err(writer.error.unwrap_or(AsciiError::UnsupportedFeature {
            diagram_type: "sankey",
            feature: "unserializable link value",
        })),
        Err(cancelled) => Err(AsciiError::Cancelled(cancelled)),
    }
}

fn write_f64(line: &mut BudgetedWrappedText<'_>, value: f64) -> Result<()> {
    if value.is_nan() {
        line.push_str("NaN")
    } else if value.is_infinite() {
        line.push_str(if value.is_sign_negative() {
            "-Infinity"
        } else {
            "Infinity"
        })
    } else {
        line.write_fmt(format_args!("{value}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;
    use merman_model::families::sankey::{SankeyGraph, SankeyLink, SankeyNode};

    #[test]
    fn renders_empty_sankey_and_links_without_declared_nodes() {
        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();

        let empty = render_sankey_diagram(
            &SankeyDiagramModel::default(),
            &options,
            AsciiExecution::for_test(&policy),
        )
        .unwrap();
        assert_eq!(empty, "sankey empty");

        let links_only = SankeyDiagramModel {
            graph: SankeyGraph {
                nodes: Vec::new(),
                links: vec![SankeyLink {
                    source: "A".to_string(),
                    target: "B".to_string(),
                    value: 5_u64.into(),
                }],
            },
        };
        let rendered =
            render_sankey_diagram(&links_only, &options, AsciiExecution::for_test(&policy))
                .unwrap();
        assert_eq!(
            rendered,
            "nodes=[]\nlinks\n  - source(bytes=1)=\"A\" target(bytes=1)=\"B\" value=5"
        );
    }

    #[test]
    fn preserves_link_order_duplicates_and_value_variants() {
        let model = SankeyDiagramModel {
            graph: SankeyGraph {
                nodes: vec![
                    SankeyNode {
                        id: "A".to_string(),
                    },
                    SankeyNode {
                        id: "B".to_string(),
                    },
                    SankeyNode {
                        id: "C".to_string(),
                    },
                ],
                links: vec![
                    SankeyLink {
                        source: "A".to_string(),
                        target: "B".to_string(),
                        value: 10.5_f64.into(),
                    },
                    SankeyLink {
                        source: "A".to_string(),
                        target: "B".to_string(),
                        value: 10.5_f64.into(),
                    },
                    SankeyLink {
                        source: "B".to_string(),
                        target: "C".to_string(),
                        value: "approx".into(),
                    },
                    SankeyLink {
                        source: "C".to_string(),
                        target: "A".to_string(),
                        value: Default::default(),
                    },
                ],
            },
        };
        let policy = AsciiResourcePolicy::default();
        let rendered = render_sankey_diagram(
            &model,
            &AsciiRenderOptions::ascii(),
            AsciiExecution::for_test(&policy),
        )
        .unwrap();
        assert_eq!(
            rendered,
            concat!(
                "nodes=[bytes=1 \"A\", bytes=1 \"B\", bytes=1 \"C\"]\n",
                "links\n",
                "  - source(bytes=1)=\"A\" target(bytes=1)=\"B\" value=10.5\n",
                "  - source(bytes=1)=\"A\" target(bytes=1)=\"B\" value=10.5\n",
                "  - source(bytes=1)=\"B\" target(bytes=1)=\"C\" value(bytes=6)=\"approx\"\n",
                "  - source(bytes=1)=\"C\" target(bytes=1)=\"A\" value=null",
            )
        );
    }

    #[test]
    fn frames_compound_json_and_rejects_excessive_nesting() {
        let model = SankeyDiagramModel {
            graph: SankeyGraph {
                nodes: Vec::new(),
                links: vec![
                    SankeyLink {
                        source: "A".to_string(),
                        target: "B".to_string(),
                        value: serde_json::json!(true),
                    },
                    SankeyLink {
                        source: "B".to_string(),
                        target: "C".to_string(),
                        value: serde_json::json!({"note": "a b\u{2028}c", "items": [1, 2]}),
                    },
                ],
            },
        };
        let policy = AsciiResourcePolicy::default();
        let rendered = render_sankey_diagram(
            &model,
            &AsciiRenderOptions::ascii(),
            AsciiExecution::for_test(&policy),
        )
        .unwrap();
        assert!(rendered.contains("value=true"));
        assert!(rendered.contains("valueJson(bytes="));

        let mut nested = serde_json::json!(1);
        for _ in 0..300 {
            nested = serde_json::json!([nested]);
        }
        let deep = SankeyDiagramModel {
            graph: SankeyGraph {
                nodes: Vec::new(),
                links: vec![SankeyLink {
                    source: "A".to_string(),
                    target: "B".to_string(),
                    value: nested,
                }],
            },
        };
        assert!(
            render_sankey_diagram(
                &deep,
                &AsciiRenderOptions::ascii(),
                AsciiExecution::for_test(&policy),
            )
            .is_err()
        );
    }
}
