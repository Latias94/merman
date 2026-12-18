use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::wardley::WardleyDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    crate::render_wardley_model(model, options, &ctx.execution).map(RenderedPrimary::structured)
}

pub fn render_fallback(
    _model: &merman_model::families::wardley::WardleyDiagramModel,
    ctx: FallbackContext<'_>,
) -> crate::Result<String> {
    (ctx.legacy)()
}

use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::{
    BudgetedTextDocument, BudgetedWrappedText, push_optional_document_field, push_wrapped_field,
    push_wrapped_list,
};
use merman_model::OperationPhase;
use merman_model::families::wardley::{
    WardleyAnnotation, WardleyAxes, WardleyDiagramModel, WardleyFlowDirection, WardleyLink,
    WardleyNode, WardleyPoint, WardleySourceStrategy,
};

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_wardley_diagram(
    model: &WardleyDiagramModel,
    options: &AsciiRenderOptions,
    execution: AsciiExecution<'_>,
) -> Result<String> {
    let layout_resources = execution.new_resource_context(OperationPhase::Layout);
    let mut document = BudgetedTextDocument::from_resources(layout_resources, options);
    execution.rebind_resource_context(document.resources_mut(), OperationPhase::Emit);

    push_optional_document_field(&mut document, "title", model.title.as_deref())?;
    push_optional_document_field(&mut document, "accTitle", model.acc_title.as_deref())?;
    push_optional_document_field(&mut document, "accDescr", model.acc_descr.as_deref())?;
    execution.checkpoint(OperationPhase::Emit)?;

    if let Some(size) = model.size {
        document.resources_mut().charge_layout_work(1)?;
        document.push_wrapped_prefixed_line_with("size ", "  ", SUMMARY_WRAP_WIDTH, |line| {
            write_f64_field(line, "", "width", size.width)?;
            write_f64_field(line, " ", "height", size.height)
        })?;
    }

    push_axes(&mut document, &model.axes, execution)?;

    if !model.nodes.is_empty() {
        document.push_line("nodes:")?;
        for node in &model.nodes {
            push_node(&mut document, node, execution)?;
        }
    }

    if !model.links.is_empty() {
        document.push_line("links:")?;
        for link in &model.links {
            push_link(&mut document, link, execution)?;
        }
    }

    if !model.trends.is_empty() {
        document.push_line("trends:")?;
        for trend in &model.trends {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "nodeId", &trend.node_id)?;
                    write_f64_field(line, " ", "targetX", trend.target_x)?;
                    write_f64_field(line, " ", "targetY", trend.target_y)
                },
            )?;
        }
    }

    if !model.pipelines.is_empty() {
        document.push_line("pipelines:")?;
        for pipeline in &model.pipelines {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "nodeId", &pipeline.node_id)?;
                    push_wrapped_list(
                        line,
                        " ",
                        "componentIds",
                        pipeline.component_ids.iter().map(String::as_str),
                    )
                },
            )?;
        }
    }

    if !model.annotations.is_empty() {
        document.push_line("annotations:")?;
        for annotation in &model.annotations {
            push_annotation(&mut document, annotation, execution)?;
        }
    }

    if let Some(point) = model.annotations_box {
        execution.checkpoint(OperationPhase::Emit)?;
        document.resources_mut().charge_layout_work(1)?;
        document.push_wrapped_prefixed_line_with(
            "annotationsBox ",
            "  ",
            SUMMARY_WRAP_WIDTH,
            |line| {
                write_f64_field(line, "", "x", point.x)?;
                write_f64_field(line, " ", "y", point.y)
            },
        )?;
    }

    if !model.notes.is_empty() {
        document.push_line("notes:")?;
        for note in &model.notes {
            push_labeled_point(&mut document, "text", &note.text, note.x, note.y, execution)?;
        }
    }

    if !model.accelerators.is_empty() {
        document.push_line("accelerators:")?;
        for accelerator in &model.accelerators {
            push_labeled_point(
                &mut document,
                "name",
                &accelerator.name,
                accelerator.x,
                accelerator.y,
                execution,
            )?;
        }
    }

    if !model.deaccelerators.is_empty() {
        document.push_line("deaccelerators:")?;
        for deaccelerator in &model.deaccelerators {
            push_labeled_point(
                &mut document,
                "name",
                &deaccelerator.name,
                deaccelerator.x,
                deaccelerator.y,
                execution,
            )?;
        }
    }

    document.finish_with_execution(execution)
}

fn push_axes(
    document: &mut BudgetedTextDocument,
    axes: &WardleyAxes,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    if axes.x_label.is_none()
        && axes.y_label.is_none()
        && axes.stages.is_empty()
        && axes.stage_boundaries.is_empty()
    {
        return Ok(());
    }
    execution.checkpoint(OperationPhase::Emit)?;
    document.resources_mut().charge_layout_work(1)?;
    document.push_wrapped_prefixed_line_with("axes ", "  ", SUMMARY_WRAP_WIDTH, |line| {
        let mut has_field = false;
        if let Some(x_label) = axes.x_label.as_deref() {
            push_wrapped_field(line, "", "xLabel", x_label)?;
            has_field = true;
        }
        if let Some(y_label) = axes.y_label.as_deref() {
            push_wrapped_field(line, field_sep(has_field), "yLabel", y_label)?;
            has_field = true;
        }
        if !axes.stages.is_empty() {
            push_wrapped_list(
                line,
                field_sep(has_field),
                "stages",
                axes.stages.iter().map(String::as_str),
            )?;
            has_field = true;
        }
        if !axes.stage_boundaries.is_empty() {
            line.push_str(field_sep(has_field))?;
            line.push_str("stageBoundaries=[")?;
            for (index, &boundary) in axes.stage_boundaries.iter().enumerate() {
                execution.checkpoint(OperationPhase::Emit)?;
                if index > 0 {
                    line.push_str(", ")?;
                }
                write_f64(line, boundary)?;
            }
            line.push_str("]")?;
        }
        Ok(())
    })
}

fn push_node(
    document: &mut BudgetedTextDocument,
    node: &WardleyNode,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Emit)?;
    document.resources_mut().charge_layout_work(1)?;
    document.push_wrapped_prefixed_line_with("  - ", "    ", SUMMARY_WRAP_WIDTH, |line| {
        push_wrapped_field(line, "", "id", &node.id)?;
        push_wrapped_field(line, " ", "label", &node.label)?;
        write_f64_field(line, " ", "x", node.x)?;
        write_f64_field(line, " ", "y", node.y)?;
        if let Some(class_name) = node.class_name.as_deref() {
            push_wrapped_field(line, " ", "className", class_name)?;
        }
        if node.in_pipeline {
            line.push_str(" inPipeline=true")?;
        }
        if node.is_pipeline_parent {
            line.push_str(" isPipelineParent=true")?;
        }
        if let Some(inertia) = node.inertia {
            line.write_fmt(format_args!(" inertia={inertia}"))?;
        }
        if let Some(strategy) = node.source_strategy {
            line.push_str(" sourceStrategy=")?;
            line.push_str(source_strategy_str(strategy))?;
        }
        if let Some(offset_x) = node.label_offset_x {
            write_f64_field(line, " ", "labelOffsetX", offset_x)?;
        }
        if let Some(offset_y) = node.label_offset_y {
            write_f64_field(line, " ", "labelOffsetY", offset_y)?;
        }
        Ok(())
    })
}

fn push_link(
    document: &mut BudgetedTextDocument,
    link: &WardleyLink,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Emit)?;
    document.resources_mut().charge_layout_work(1)?;
    document.push_wrapped_prefixed_line_with("  - ", "    ", SUMMARY_WRAP_WIDTH, |line| {
        push_wrapped_field(line, "", "source", &link.source)?;
        push_wrapped_field(line, " ", "target", &link.target)?;
        line.write_fmt(format_args!(" dashed={}", link.dashed))?;
        if let Some(flow) = link.flow {
            line.push_str(" flow=")?;
            line.push_str(flow_direction_str(flow))?;
        }
        if let Some(label) = link.label.as_deref() {
            push_wrapped_field(line, " ", "label", label)?;
        }
        Ok(())
    })
}

fn push_annotation(
    document: &mut BudgetedTextDocument,
    annotation: &WardleyAnnotation,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Emit)?;
    document.resources_mut().charge_layout_work(1)?;
    document.push_wrapped_prefixed_line_with("  - ", "    ", SUMMARY_WRAP_WIDTH, |line| {
        write_f64_field(line, "", "number", annotation.number)?;
        line.push_str(" coordinates=[")?;
        for (index, &point) in annotation.coordinates.iter().enumerate() {
            execution.checkpoint(OperationPhase::Emit)?;
            if index > 0 {
                line.push_str(", ")?;
            }
            write_point(line, point)?;
        }
        line.push_str("]")?;
        if let Some(text) = annotation.text.as_deref() {
            push_wrapped_field(line, " ", "text", text)?;
        }
        Ok(())
    })
}

fn push_labeled_point(
    document: &mut BudgetedTextDocument,
    key: &str,
    value: &str,
    x: f64,
    y: f64,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Emit)?;
    document.resources_mut().charge_layout_work(1)?;
    document.push_wrapped_prefixed_line_with("  - ", "    ", SUMMARY_WRAP_WIDTH, |line| {
        push_wrapped_field(line, "", key, value)?;
        write_f64_field(line, " ", "x", x)?;
        write_f64_field(line, " ", "y", y)
    })
}

fn source_strategy_str(strategy: WardleySourceStrategy) -> &'static str {
    match strategy {
        WardleySourceStrategy::Build => "build",
        WardleySourceStrategy::Buy => "buy",
        WardleySourceStrategy::Outsource => "outsource",
        WardleySourceStrategy::Market => "market",
    }
}

fn flow_direction_str(flow: WardleyFlowDirection) -> &'static str {
    match flow {
        WardleyFlowDirection::Forward => "forward",
        WardleyFlowDirection::Backward => "backward",
        WardleyFlowDirection::Bidirectional => "bidirectional",
    }
}

fn field_sep(has_field: bool) -> &'static str {
    if has_field { " " } else { "" }
}

fn write_point(line: &mut BudgetedWrappedText<'_>, point: WardleyPoint) -> Result<()> {
    line.push_str("(")?;
    write_f64(line, point.x)?;
    line.push_str(", ")?;
    write_f64(line, point.y)?;
    line.push_str(")")
}

fn write_f64_field(
    line: &mut BudgetedWrappedText<'_>,
    separator: &str,
    key: &str,
    value: f64,
) -> Result<()> {
    line.write_fmt(format_args!("{separator}{key}="))?;
    write_f64(line, value)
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
    use merman_model::families::wardley::{
        WardleyAccelerator, WardleyDeaccelerator, WardleyNote, WardleyPipeline, WardleySize,
        WardleyTrend,
    };

    #[test]
    fn renders_full_wardley_map_sections() {
        let model = WardleyDiagramModel {
            title: Some("Tea Shop".to_string()),
            acc_title: Some("Tea Map".to_string()),
            acc_descr: Some("Value chain".to_string()),
            size: Some(WardleySize {
                width: 800.0,
                height: 600.0,
            }),
            axes: WardleyAxes {
                x_label: Some("Evolution".to_string()),
                y_label: Some("Value Chain".to_string()),
                stages: vec!["Genesis".to_string(), "Commodity".to_string()],
                stage_boundaries: vec![0.25, 0.75],
            },
            nodes: vec![
                WardleyNode {
                    id: "kettle".to_string(),
                    label: "Kettle".to_string(),
                    x: 0.45,
                    y: 0.6,
                    class_name: Some("appliance".to_string()),
                    label_offset_x: Some(5.0),
                    label_offset_y: Some(-2.0),
                    in_pipeline: true,
                    is_pipeline_parent: true,
                    inertia: Some(true),
                    source_strategy: Some(WardleySourceStrategy::Buy),
                },
                WardleyNode {
                    id: "power".to_string(),
                    label: "Power".to_string(),
                    x: 0.9,
                    y: 0.1,
                    class_name: None,
                    label_offset_x: None,
                    label_offset_y: None,
                    in_pipeline: false,
                    is_pipeline_parent: false,
                    inertia: None,
                    source_strategy: None,
                },
            ],
            links: vec![WardleyLink {
                source: "kettle".to_string(),
                target: "power".to_string(),
                dashed: true,
                label: Some("uses".to_string()),
                flow: Some(WardleyFlowDirection::Forward),
            }],
            trends: vec![WardleyTrend {
                node_id: "kettle".to_string(),
                target_x: 0.7,
                target_y: 0.6,
            }],
            pipelines: vec![WardleyPipeline {
                node_id: "kettle".to_string(),
                component_ids: vec!["power".to_string()],
            }],
            annotations: vec![WardleyAnnotation {
                number: 1.0,
                coordinates: vec![WardleyPoint { x: 0.45, y: 0.6 }],
                text: Some("Standardize".to_string()),
            }],
            annotations_box: Some(WardleyPoint { x: 0.2, y: 0.8 }),
            notes: vec![WardleyNote {
                text: "Key asset".to_string(),
                x: 0.5,
                y: 0.5,
            }],
            accelerators: vec![WardleyAccelerator {
                name: "OpenSpec".to_string(),
                x: 0.6,
                y: 0.3,
            }],
            deaccelerators: vec![WardleyDeaccelerator {
                name: "Regulation".to_string(),
                x: 0.3,
                y: 0.4,
            }],
        };

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered = render_wardley_diagram(&model, &options, AsciiExecution::for_test(&policy))
            .expect("wardley diagram should render");

        assert!(rendered.contains("title(bytes=8)=\"Tea Shop\""));
        assert!(rendered.contains("size width=800 height=600"));
        assert!(rendered.contains("xLabel(bytes=9)=\"Evolution\""));
        assert!(rendered.contains("yLabel(bytes=11)=\"Value Chain\""));
        assert!(rendered.contains("stageBoundaries=[0.25, 0.75]"));
        assert!(rendered.contains("nodes:"));
        assert!(rendered.contains("className(bytes=9)=\"appliance\""));
        assert_eq!(rendered.matches("inPipeline=true").count(), 1);
        assert_eq!(rendered.matches("isPipelineParent=true").count(), 1);
        assert!(rendered.contains("inertia=true"));
        assert!(rendered.contains("sourceStrategy=buy"));
        assert!(rendered.contains("labelOffsetX=5"));
        assert!(rendered.contains("labelOffsetY=-2"));
        assert!(rendered.contains("links:"));
        assert!(rendered.contains("dashed=true"));
        assert!(rendered.contains("flow=forward"));
        assert!(rendered.contains("trends:"));
        assert!(rendered.contains("targetX=0.7"));
        assert!(rendered.contains("pipelines:"));
        assert!(rendered.contains("componentIds=["));
        assert!(rendered.contains("annotations:"));
        assert!(rendered.contains("number=1"));
        assert!(rendered.contains("annotationsBox x=0.2 y=0.8"));
        assert!(rendered.contains("notes:"));
        assert!(rendered.contains("accelerators:"));
        assert!(rendered.contains("deaccelerators:"));
    }

    #[test]
    fn renders_empty_model_and_nonfinite_numbers() {
        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let empty = render_wardley_diagram(
            &WardleyDiagramModel::default(),
            &options,
            AsciiExecution::for_test(&policy),
        )
        .expect("empty wardley diagram should render");
        assert!(empty.is_empty());

        let nonfinite = WardleyDiagramModel {
            annotations: vec![WardleyAnnotation {
                number: f64::INFINITY,
                coordinates: vec![WardleyPoint {
                    x: f64::NAN,
                    y: f64::NEG_INFINITY,
                }],
                text: None,
            }],
            ..Default::default()
        };
        let rendered =
            render_wardley_diagram(&nonfinite, &options, AsciiExecution::for_test(&policy))
                .expect("nonfinite numbers should render");
        assert!(rendered.contains("number=Infinity"));
        assert!(rendered.contains("(NaN, -Infinity)"));
    }
}
