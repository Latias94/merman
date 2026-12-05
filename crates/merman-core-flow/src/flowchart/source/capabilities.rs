//! Capability admission over the parser's existing statement replay.

#[cfg(not(feature = "rich-html"))]
use super::TitleKind;
use super::{StatementEvent, StatementReplay, Stmt};
use merman_model::source::SourceCapability;
use merman_model::{OperationControl, OperationControlResult};

pub(super) fn validate_statements<Text: AsRef<str>>(
    ast: &impl StatementReplay<Text>,
    control: &OperationControl,
) -> OperationControlResult<Result<(), SourceCapability>> {
    let arena = ast.arena();
    for (index, node) in arena.occurrences.iter().enumerate() {
        if index.is_multiple_of(128) {
            control.checkpoint()?;
        }
        let attributes = arena.node_attributes(node);
        if !cfg!(feature = "source-config")
            && attributes.is_some_and(|attributes| attributes.shape_data.is_some())
        {
            return Ok(Err(SourceCapability::SourceConfig));
        }
        if !cfg!(feature = "css-styles")
            && attributes.is_some_and(|attributes| !attributes.classes.is_empty())
        {
            return Ok(Err(SourceCapability::CssStyles));
        }
        #[cfg(not(feature = "rich-html"))]
        {
            let label = attributes.and_then(|attributes| attributes.label.as_ref());
            if let Err(capability) = validate_label(
                label.map_or_else(|| node.id.as_ref(), |label| label.text.as_str()),
                label.is_some_and(|label| label.kind == TitleKind::Markdown),
                control,
            )? {
                return Ok(Err(capability));
            }
        }
    }

    for (index, event) in ast.walk().enumerate() {
        if index.is_multiple_of(128) {
            control.checkpoint()?;
        }
        let StatementEvent::Enter(stmt) = event else {
            continue;
        };
        match stmt {
            Stmt::ShapeData { .. } if !cfg!(feature = "source-config") => {
                return Ok(Err(SourceCapability::SourceConfig));
            }
            Stmt::Style(_) | Stmt::ClassDef(_) | Stmt::ClassAssign(_) | Stmt::LinkStyle(_)
                if !cfg!(feature = "css-styles") =>
            {
                return Ok(Err(SourceCapability::CssStyles));
            }
            Stmt::Click(_) if !cfg!(feature = "links") => {
                return Ok(Err(SourceCapability::Links));
            }
            #[cfg(not(feature = "rich-html"))]
            Stmt::Subgraph(subgraph) => {
                let header = &subgraph.header;
                if let Err(capability) = validate_label(
                    &header.raw_title,
                    header.title_kind == TitleKind::Markdown,
                    control,
                )? {
                    return Ok(Err(capability));
                }
            }
            #[cfg(not(feature = "rich-html"))]
            Stmt::Chain { edge_segments, .. } => {
                for segment in arena.edge_segments(edge_segments.clone()) {
                    if let Some(label) = &segment.label
                        && let Err(capability) =
                            validate_label(&label.text, label.kind == TitleKind::Markdown, control)?
                    {
                        return Ok(Err(capability));
                    }
                }
            }
            #[cfg(not(feature = "rich-html"))]
            Stmt::Click(click) => {
                if let Some(tooltip) = &click.tooltip
                    && let Err(capability) = validate_label(tooltip, false, control)?
                {
                    return Ok(Err(capability));
                }
            }
            #[cfg(not(feature = "rich-html"))]
            Stmt::AccessibilityValue(text) => {
                if let Err(capability) = validate_label(text, false, control)? {
                    return Ok(Err(capability));
                }
            }
            _ => {}
        }
    }
    control.checkpoint()?;
    Ok(Ok(()))
}

#[cfg(not(feature = "rich-html"))]
fn validate_label(
    text: &str,
    markdown: bool,
    control: &OperationControl,
) -> OperationControlResult<Result<(), SourceCapability>> {
    if markdown {
        return Ok(Err(SourceCapability::RichHtml));
    }
    merman_markup::plain::validate_label_controlled(text, control)
}

#[cfg(all(
    feature = "source-config",
    not(all(feature = "rich-html", feature = "links"))
))]
pub(super) fn validate_shape_data(
    documents: &std::collections::HashMap<String, Result<super::ShapeDataDocument, String>>,
    control: &OperationControl,
) -> OperationControlResult<Result<(), SourceCapability>> {
    use super::shape_data::metadata_string;
    #[cfg(not(feature = "rich-html"))]
    use super::shape_data::sanitize_shape_label_type;

    let mut missing_links = false;
    for document in documents
        .values()
        .filter_map(|document| document.as_ref().ok())
    {
        control.checkpoint()?;
        let value = &document.value;
        if !cfg!(feature = "links") && value.get("img").and_then(metadata_string).is_some() {
            missing_links = true;
        }
        #[cfg(not(feature = "rich-html"))]
        if let Some(label) = value.get("label").and_then(metadata_string) {
            let kind = value.get("labelType").and_then(super::value_to_string);
            let markdown = sanitize_shape_label_type(kind.as_deref()) == TitleKind::Markdown;
            if let Err(capability) = validate_label(&label, markdown, control)? {
                return Ok(Err(capability));
            }
        }
    }
    Ok(if missing_links {
        Err(SourceCapability::Links)
    } else {
        Ok(())
    })
}
