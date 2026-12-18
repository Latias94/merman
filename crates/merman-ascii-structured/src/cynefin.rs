use merman_ascii_core::output::{FallbackContext, FamilyContext, RenderedPrimary};

pub fn render_primary(
    model: &merman_model::families::cynefin::CynefinDiagramModel,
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
const DOMAINS: [&str; 5] = [
    "Complex",
    "Complicated",
    "Confusion / Disorder",
    "Chaotic",
    "Clear",
];
fn domain_name(raw: &str) -> &str {
    DOMAINS
        .iter()
        .copied()
        .find(|name| name.eq_ignore_ascii_case(raw))
        .unwrap_or(raw)
}
pub fn render_fallback(model: &CynefinDiagramModel, ctx: FallbackContext<'_>) -> Result<String> {
    let mut doc = ctx.reading()?;
    if let Some(title) = &model.title {
        doc.title(title)?;
    }
    if model.title.as_deref().is_none_or(str::is_empty)
        && model.domains.is_empty()
        && model.transitions.is_empty()
    {
        doc.title("Cynefin")?;
        for name in DOMAINS {
            doc.line(name)?;
        }
    }
    for domain in &model.domains {
        let mut section = doc.section(domain_name(&domain.name))?;
        for item in &domain.items {
            section.item(&item.label)?;
        }
    }
    for transition in &model.transitions {
        doc.line(&format!(
            "{} -> {}  {}",
            domain_name(&transition.from),
            domain_name(&transition.to),
            transition.label.as_deref().unwrap_or_default()
        ))?;
    }
    doc.finish()
}
fn visual(
    model: &CynefinDiagramModel,
    options: &AsciiRenderOptions,
    execution: &AsciiExecution<'_>,
) -> Result<String> {
    let resources = execution.new_resource_context(OperationPhase::Layout);
    let glyphs = Glyphs::new(options);
    let cols = execution.max_width().unwrap_or(66).clamp(26, 66) / 2 - 1;
    let width = 2 * cols + 2;
    let mut items: [Vec<&str>; 5] = Default::default();
    for domain in &model.domains {
        resources.charge_layout_work(domain.items.len() + 1)?;
        let index = DOMAINS
            .iter()
            .position(|name| name.eq_ignore_ascii_case(&domain.name))
            .unwrap_or(2);
        items[index].extend(domain.items.iter().map(|item| item.label.as_str()));
    }
    let mut cards = Vec::new();
    for (index, name) in DOMAINS.iter().enumerate() {
        let subtitle = [
            "Probe / Sense / Respond",
            "Sense / Analyze / Respond",
            "",
            "Act / Sense / Respond",
            "Sense / Categorize / Respond",
        ][index]
            .replace(" / ", glyphs.separator);
        let size = if index == 2 { cols.max(24) } else { cols };
        let card = Card {
            title: Some(name),
            title_in_border: label::width(name, options) + 4 <= size,
            subtitle: (items[index].is_empty() && !subtitle.is_empty()).then_some(&subtitle),
            body: &items[index],
            ..Default::default()
        }
        .layout_padded(size, options, &resources)?;
        cards.push(card);
    }
    let title = if let Some(title) = &model.title {
        label::wrap(title, width, options, &resources)?
    } else {
        Vec::new()
    };
    let mut footer = Vec::new();
    for transition in &model.transitions {
        let mut text = format!(
            "{} {} {}",
            domain_name(&transition.from),
            glyphs.arrows[2],
            domain_name(&transition.to)
        );
        if let Some(label) = &transition.label {
            text.push_str(glyphs.separator);
            text.push_str(label);
        }
        footer.extend(label::wrap(&text, width, options, &resources)?);
    }
    let middle = title.len() + cards[0].height().max(cards[1].height());
    let lower = middle + cards[2].height();
    let end = lower + cards[3].height().max(cards[4].height());
    let height = end + footer.len();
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
    for (index, (x, y)) in [
        (0, title.len()),
        (cols + 2, title.len()),
        ((width - cols.max(24)) / 2, middle),
        (0, lower),
        (cols + 2, lower),
    ]
    .into_iter()
    .enumerate()
    {
        cards[index].draw(&mut canvas, CellPoint { x, y }, &resources)?;
    }
    for (row, line) in footer.iter().enumerate() {
        canvas.write_text_role(0, end + row, line, Role::EdgeLabel)?;
    }
    canvas.finish_with_options_with_execution(options, execution.with_trimmed_canvas())
}

use crate::Result;
use crate::operation::AsciiExecution;
use crate::options::AsciiRenderOptions;
use crate::safe_text::{BudgetedTextDocument, push_optional_document_field, push_wrapped_field};
use merman_model::OperationPhase;
use merman_model::families::cynefin::CynefinDiagramModel;

const SUMMARY_WRAP_WIDTH: usize = 80;

pub(super) fn render_cynefin_diagram(
    model: &CynefinDiagramModel,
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

    for domain in &model.domains {
        execution.checkpoint(OperationPhase::Emit)?;
        document.resources_mut().charge_layout_work(1)?;
        document.push_wrapped_prefixed_line_with("domain ", "  ", SUMMARY_WRAP_WIDTH, |line| {
            push_wrapped_field(line, "", "name", &domain.name)
        })?;
        for item in &domain.items {
            execution.checkpoint(OperationPhase::Emit)?;
            document.resources_mut().charge_layout_work(1)?;
            document.push_wrapped_prefixed_line_with(
                "  - ",
                "    ",
                SUMMARY_WRAP_WIDTH,
                |line| push_wrapped_field(line, "", "item", &item.label),
            )?;
        }
    }

    for transition in &model.transitions {
        execution.checkpoint(OperationPhase::Emit)?;
        document.resources_mut().charge_layout_work(1)?;
        document.push_wrapped_prefixed_line_with(
            "transition ",
            "  ",
            SUMMARY_WRAP_WIDTH,
            |line| {
                push_wrapped_field(line, "", "from", &transition.from)?;
                push_wrapped_field(line, " ", "to", &transition.to)?;
                if let Some(label) = transition.label.as_deref() {
                    push_wrapped_field(line, " ", "label", label)?;
                }
                Ok(())
            },
        )?;
    }

    document.finish_with_execution(execution)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::AsciiResourcePolicy;
    use merman_model::families::cynefin::{
        CynefinDomainModel, CynefinItemModel, CynefinTransitionModel,
    };

    #[test]
    fn renders_cynefin_headers_domains_and_transitions() {
        let model = CynefinDiagramModel {
            title: Some("Map".to_string()),
            acc_title: Some("Acc".to_string()),
            acc_descr: Some("Desc".to_string()),
            domains: vec![
                CynefinDomainModel {
                    name: "Clear".to_string(),
                    items: vec![
                        CynefinItemModel {
                            label: "SOP".to_string(),
                        },
                        CynefinItemModel {
                            label: "FAQ".to_string(),
                        },
                    ],
                },
                CynefinDomainModel {
                    name: "Chaos".to_string(),
                    items: Vec::new(),
                },
            ],
            transitions: vec![
                CynefinTransitionModel {
                    from: "Clear".to_string(),
                    to: "Chaos".to_string(),
                    label: Some("Fail".to_string()),
                },
                CynefinTransitionModel {
                    from: "Chaos".to_string(),
                    to: "Clear".to_string(),
                    label: None,
                },
            ],
        };

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered = render_cynefin_diagram(&model, &options, AsciiExecution::for_test(&policy))
            .expect("cynefin diagram should render");

        assert_eq!(
            rendered,
            concat!(
                "title(bytes=3)=\"Map\"\n",
                "accTitle(bytes=3)=\"Acc\"\n",
                "accDescr(bytes=4)=\"Desc\"\n",
                "domain name(bytes=5)=\"Clear\"\n",
                "  - item(bytes=3)=\"SOP\"\n",
                "  - item(bytes=3)=\"FAQ\"\n",
                "domain name(bytes=5)=\"Chaos\"\n",
                "transition from(bytes=5)=\"Clear\" to(bytes=5)=\"Chaos\" label(bytes=4)=\"Fail\"\n",
                "transition from(bytes=5)=\"Chaos\" to(bytes=5)=\"Clear\"",
            )
        );
    }

    #[test]
    fn quotes_and_escapes_control_characters_in_cynefin_labels() {
        let model = CynefinDiagramModel {
            domains: vec![CynefinDomainModel {
                name: "A\nB\u{1b}\"C".to_string(),
                items: Vec::new(),
            }],
            ..Default::default()
        };

        let options = AsciiRenderOptions::ascii();
        let policy = AsciiResourcePolicy::default();
        let rendered = render_cynefin_diagram(&model, &options, AsciiExecution::for_test(&policy))
            .expect("cynefin diagram with control chars should render safely");

        assert_eq!(rendered, r#"domain name(bytes=6)="A\nB\u{1B}\"C""#);
    }
}
