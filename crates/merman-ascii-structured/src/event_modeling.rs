use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::event_modeling::EventModelingDiagramModel,
    ctx: FamilyContext<'_>,
) -> crate::Result<RenderedPrimary> {
    let options = &ctx.policies.options;

    visual(model, options, &ctx.execution).map(RenderedPrimary::diagrammatic)
}

use merman_ascii_core::{
    AsciiColorRole as Role,
    canvas::Canvas,
    primitives::{Card, CellPoint, Glyphs, label},
};
fn caption(frame: &EventModelingFrame) -> String {
    format!(
        "{} {} {}",
        frame.name, frame.model_entity_type, frame.entity_identifier
    )
}
fn details(frame: &EventModelingFrame) -> Vec<&str> {
    [
        frame.data_inline_value.as_deref(),
        frame.data_reference.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect()
}
pub fn render_fallback(
    model: &EventModelingDiagramModel,
    ctx: FallbackContext<'_>,
) -> Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = &model.title {
        doc.title(title)?;
    }
    for frame in &model.frames {
        doc.line(&caption(frame))?;
        for source in &frame.source_frames {
            doc.indented(1, &format!("From {source}"))?;
        }
        for data in details(frame) {
            doc.indented(1, data)?;
        }
    }
    if !model.data_entities.is_empty() {
        let mut section = doc.section("Data")?;
        for data in &model.data_entities {
            section.item(&data.name)?;
            for line in data.data_block_value.lines() {
                section.item(line.trim())?;
            }
        }
    }
    doc.finish()
}
fn visual(
    model: &EventModelingDiagramModel,
    options: &AsciiRenderOptions,
    execution: &AsciiExecution<'_>,
) -> Result<String> {
    let resources = execution.new_resource_context(OperationPhase::Layout);
    let glyphs = Glyphs::new(options);
    let mut cards = Vec::new();
    let mut positions = std::collections::HashMap::new();
    let mut heights = [3; 3];
    let mut edges = Vec::new();
    let mut width = 20;
    let mut previous = None;
    let mut run_source = None;
    for (index, frame) in model.frames.iter().enumerate() {
        resources.charge_layout_work(frame.name.len() + 1)?;
        positions.insert(frame.name.as_str(), index);
    }
    for (index, frame) in model.frames.iter().enumerate() {
        resources.charge_layout_work(frame.source_frames.len() + 1)?;
        let lane = match frame.model_entity_type.as_str() {
            "ui" | "pcr" | "processor" => 0,
            "cmd" | "command" | "readmodel" | "rmo" => 1,
            _ => 2,
        };
        let text = caption(frame);
        let cols = (label::width(&text, options) + 4).clamp(12, 26);
        let card = Card {
            title: Some(&text),
            body: &details(frame),
            ..Default::default()
        }
        .layout_padded(cols, options, &resources)?;
        heights[lane] = heights[lane].max(card.height());
        cards.push((lane, width, cols, card));
        width = resources.checked_grid_add(width, cols + 5)?;
        if let Some((last, prior_lane)) = previous
            && prior_lane != lane
        {
            run_source = Some(last);
        }
        if frame.source_frames.is_empty() {
            if frame.frame_kind != "resetframe"
                && let Some(source) = run_source
            {
                edges.push((source, index, false));
            }
        } else {
            for name in &frame.source_frames {
                if let Some(&source) = positions.get(name.as_str()) {
                    edges.push((source, index, true));
                }
            }
        }
        previous = Some((index, lane));
    }
    // The last card has no following gutter to carry a self-loop.
    width -= 5;
    if edges
        .iter()
        .any(|&(source, target, _)| source == target && target + 1 == cards.len())
    {
        width = resources.checked_grid_add(width, 1)?;
    }
    let title = if let Some(title) = &model.title {
        label::wrap(title, width, options, &resources)?
    } else {
        Vec::new()
    };
    let top = title.len();
    let starts = [top, top + heights[0] + 1, top + heights[0] + heights[1] + 2];
    let data_top = starts[2] + heights[2];
    let mut data_lines = Vec::new();
    if !model.data_entities.is_empty() {
        data_lines.push(String::from("Data"));
        for entity in &model.data_entities {
            resources.charge_layout_work(entity.name.len() + entity.data_block_value.len() + 1)?;
            data_lines.extend(label::wrap(
                &format!("{}: {}", entity.name, entity.data_block_value),
                width,
                options,
                &resources,
            )?);
        }
    }
    let height = resources.checked_grid_add(data_top, data_lines.len())?;
    execution.admit_primary_extent(width, height, options.terminal_width_profile)?;
    let mut canvas = Canvas::try_with_controlled_resources(
        width,
        height,
        options.terminal_width_profile,
        &resources,
    )?;
    for (row, line) in title.iter().enumerate() {
        canvas.write_text_role(0, row, line, Role::Title)?;
    }
    for (index, name) in ["UI/Automation", "Command/Read Model", "Events"]
        .iter()
        .enumerate()
    {
        canvas.write_text_role(0, starts[index] + 1, name, Role::ChartSeries(index))?;
    }
    for (source, target, dashed) in edges {
        let (from, left, cols, _) = cards[source];
        let (to, right, _, _) = cards[target];
        let x = left + cols;
        let y = starts[from] + 1;
        let end = starts[to] + 1;
        let bend = right - 3;
        let role = Role::EdgeLine;
        let charge_route = |first: usize, last: usize, route: usize| -> Result<()> {
            // Each inclusive leg writes its own endpoints, including both corners.
            for length in [first.abs_diff(last), y.abs_diff(route), end.abs_diff(route)] {
                resources.charge_layout_work(resources.checked_work_add(length, 1)?)?;
            }
            Ok(())
        };
        let dash = if dashed {
            if glyphs.horizontal == '-' { '.' } else { '┄' }
        } else {
            glyphs.horizontal
        };
        if source >= target {
            let start = left - 1;
            let finish = right + cards[target].2;
            let route = if from == 2 {
                starts[2] - 1
            } else {
                starts[from] + heights[from]
            };
            let turn = if source == target { start } else { finish + 1 };
            let exit = if source == target { x } else { start };
            charge_route(turn, exit, route)?;
            resources.charge_layout_work(1)?; // arrow
            for col in turn..=exit {
                canvas.try_set_role(col, route, dash, role)?;
            }
            for (col, anchor) in [(exit, y), (turn, end)] {
                for row in anchor.min(route)..=anchor.max(route) {
                    canvas.try_set_role(col, row, glyphs.vertical, role)?;
                }
            }
            canvas.try_set_role(
                if source == target { start } else { finish },
                end,
                if source == target {
                    glyphs.arrows[2]
                } else {
                    glyphs.arrows[0]
                },
                Role::EdgeArrow,
            )?;
            continue;
        }
        if target == source + 1 {
            resources.charge_layout_work(right - x)?;
            resources.charge_layout_work(y.abs_diff(end))?;
            for col in x..bend {
                canvas.try_set_role(col, y, dash, role)?;
            }
            if y != end {
                canvas.try_set_role(bend, y, glyphs.rounded[if y < end { 1 } else { 3 }], role)?;
                for row in y.min(end) + 1..y.max(end) {
                    canvas.try_set_role(bend, row, glyphs.vertical, role)?;
                }
                canvas.try_set_role(
                    bend,
                    end,
                    glyphs.rounded[if y < end { 2 } else { 0 }],
                    role,
                )?;
            } else {
                canvas.try_set_role(bend, end, dash, role)?;
            }
        } else {
            let row = starts[from] + heights[from];
            let route = if from == 2 { starts[2] - 1 } else { row };
            charge_route(x + 1, bend, route)?;
            resources.charge_layout_work(3)?; // source stub, target stub and arrow
            for col in x + 1..=bend {
                canvas.try_set_role(col, route, dash, role)?;
            }
            for (col, anchor) in [(x + 1, y), (bend, end)] {
                for row in anchor.min(route)..=anchor.max(route) {
                    canvas.try_set_role(col, row, glyphs.vertical, role)?;
                }
            }
            canvas.try_set_role(x, y, dash, role)?;
        }
        canvas.try_set_role(right - 2, end, dash, role)?;
        canvas.try_set_role(right - 1, end, glyphs.arrows[2], Role::EdgeArrow)?;
    }
    for (lane, x, _, card) in cards {
        card.draw(&mut canvas, CellPoint { x, y: starts[lane] }, &resources)?;
    }
    for (index, line) in data_lines.iter().enumerate() {
        canvas.write_text_role(0, data_top + index, line, Role::Text)?;
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}

use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::{
    BudgetedTextDocument, push_optional_document_field, push_wrapped_field, push_wrapped_list,
};
use merman_model::OperationPhase;
use merman_model::families::event_modeling::{EventModelingDiagramModel, EventModelingFrame};

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_event_modeling_diagram(
    model: &EventModelingDiagramModel,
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

    if !model.frames.is_empty() {
        document.push_line("frames:")?;
        for frame in &model.frames {
            push_frame(&mut document, frame, execution)?;
        }
    }

    if !model.data_entities.is_empty() {
        document.push_line("dataEntities:")?;
        for entity in &model.data_entities {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| {
                    push_wrapped_field(line, "", "name", &entity.name)?;
                    push_wrapped_field(line, " ", "dataBlockValue", &entity.data_block_value)
                },
            )?;
        }
    }

    document.finish_with_execution(execution)
}

fn push_frame(
    document: &mut BudgetedTextDocument,
    frame: &EventModelingFrame,
    execution: AsciiExecution<'_>,
) -> Result<()> {
    execution.checkpoint(OperationPhase::Emit)?;
    document.resources_mut().charge_layout_work(1)?;
    document.push_wrapped_prefixed_line_with("  - ", "    ", SUMMARY_WRAP_WIDTH, |line| {
        push_wrapped_field(line, "", "name", &frame.name)?;
        push_wrapped_field(line, " ", "frameKind", &frame.frame_kind)?;
        push_wrapped_field(line, " ", "modelEntityType", &frame.model_entity_type)?;
        push_wrapped_field(line, " ", "entityIdentifier", &frame.entity_identifier)?;
        if !frame.source_frames.is_empty() {
            push_wrapped_list(
                line,
                " ",
                "sourceFrames",
                frame.source_frames.iter().map(String::as_str),
            )?;
        }
        if let Some(inline_value) = frame.data_inline_value.as_deref() {
            push_wrapped_field(line, " ", "dataInlineValue", inline_value)?;
        }
        if let Some(data_reference) = frame.data_reference.as_deref() {
            push_wrapped_field(line, " ", "dataReference", data_reference)?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;
    use merman_model::families::event_modeling::EventModelingDataEntity;

    #[test]
    fn renders_frames_and_data_entities() {
        let model = EventModelingDiagramModel {
            title: Some("Checkout".to_string()),
            acc_title: Some("Checkout Flow".to_string()),
            acc_descr: Some("Order capture".to_string()),
            frames: vec![
                EventModelingFrame {
                    name: "PlaceOrder".to_string(),
                    frame_kind: "command".to_string(),
                    model_entity_type: "cmd".to_string(),
                    entity_identifier: "place_order".to_string(),
                    source_frames: vec!["CartView".to_string()],
                    data_inline_value: Some("{\"id\":1}".to_string()),
                    data_reference: Some("OrderSchema".to_string()),
                },
                EventModelingFrame {
                    name: "OrderPlaced".to_string(),
                    frame_kind: "event".to_string(),
                    model_entity_type: "evt".to_string(),
                    entity_identifier: "order_placed".to_string(),
                    source_frames: Vec::new(),
                    data_inline_value: None,
                    data_reference: None,
                },
            ],
            data_entities: vec![EventModelingDataEntity {
                name: "OrderSchema".to_string(),
                data_block_value: "id: string".to_string(),
            }],
        };

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered =
            render_event_modeling_diagram(&model, &options, AsciiExecution::for_test(&policy))
                .expect("event modeling diagram should render");

        assert!(rendered.contains("title(bytes=8)=\"Checkout\""));
        assert!(rendered.contains("accTitle(bytes=13)=\"Checkout Flow\""));
        assert!(rendered.contains("accDescr(bytes=13)=\"Order capture\""));
        assert!(rendered.contains("frames:"));
        assert!(rendered.contains("name(bytes=10)=\"PlaceOrder\""));
        assert!(rendered.contains("frameKind(bytes=7)=\"command\""));
        assert!(rendered.contains("modelEntityType(bytes=3)=\"cmd\""));
        assert!(rendered.contains("entityIdentifier(bytes=11)=\"place_order\""));
        assert_eq!(rendered.matches("sourceFrames=").count(), 1);
        assert_eq!(rendered.matches("dataInlineValue(").count(), 1);
        assert_eq!(rendered.matches("dataReference(").count(), 1);
        assert!(rendered.contains("dataEntities:"));
        assert!(rendered.contains("dataBlockValue(bytes=10)=\"id: string\""));
    }

    #[test]
    fn renders_empty_model_and_escapes_controls() {
        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let empty = render_event_modeling_diagram(
            &EventModelingDiagramModel::default(),
            &options,
            AsciiExecution::for_test(&policy),
        )
        .expect("empty event modeling diagram should render");
        assert!(empty.is_empty());

        let unsafe_model = EventModelingDiagramModel {
            data_entities: vec![EventModelingDataEntity {
                name: "bad\u{1b}name".to_string(),
                data_block_value: "line1\nline2".to_string(),
            }],
            ..Default::default()
        };
        let rendered = render_event_modeling_diagram(
            &unsafe_model,
            &options,
            AsciiExecution::for_test(&policy),
        )
        .expect("control characters should be safely escaped");
        assert!(!rendered.contains('\u{1b}'));
        assert!(rendered.contains(r"\u{1B}"));
        assert!(rendered.contains(r"line1\nline2"));
    }
}
