use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::{
    BudgetedTextDocument, BudgetedWrappedText, push_line_list, push_wrapped_field,
};
use merman_model::OperationPhase;
use merman_model::families::sankey::SankeyDiagramModel;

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
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "source", &link.source)?;
                    push_wrapped_field(line, " ", "target", &link.target)?;
                    if let Some(text) = link.value.as_str() {
                        push_wrapped_field(line, " ", "value", text)
                    } else if let Some(number) = link.value.as_f64() {
                        line.push_str(" value=")?;
                        write_f64(line, number)
                    } else {
                        line.push_str(" value=")?;
                        line.write_fmt(format_args!("{}", link.value))
                    }
                },
            )?;
        }
    }

    document.finish_with_execution(execution)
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
}
