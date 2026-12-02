use super::*;

pub(super) const CLASS_GRAPH_MARGIN_PX: f64 = 8.0;

pub(super) struct ClassAccessibility<'a> {
    title: Option<(String, &'a str)>,
    description: Option<(String, &'a str)>,
}

impl<'a> ClassAccessibility<'a> {
    pub(super) fn prepare(
        model: &'a ClassSvgModel,
        diagram_id: SvgDiagramId<'_>,
        work: &merman_render_core::resources::OperationWorkMeter,
    ) -> Result<Self> {
        let prepare = |prefix, text: Option<&'a str>| -> Result<_> {
            text.filter(|text| !text.is_empty())
                .map(|text| {
                    let mut id = BoundedSvgOutput::new(work);
                    let _ = write!(id, "{prefix}{diagram_id}");
                    Ok((id.finish()?, text))
                })
                .transpose()
        };
        Ok(Self {
            title: prepare("chart-title-", model.model().acc_title.as_deref())?,
            description: prepare("chart-desc-", model.model().acc_descr.as_deref())?,
        })
    }

    pub(super) fn reserved_suffixes(&self, diagram_id: SvgDiagramId<'_>) -> [Option<&str>; 2] {
        [&self.title, &self.description].map(|entry| {
            entry
                .as_ref()?
                .0
                .strip_prefix(diagram_id.semantic_str())?
                .strip_prefix('-')
        })
    }
}

pub(super) fn write_class_svg_document(
    out: &mut impl SvgOutput,
    accessibility: &ClassAccessibility<'_>,
    diagram_id: SvgDiagramId<'_>,
    aria_roledescription: &str,
    root_context: &root_svg::RootViewportContext<'_>,
    viewport: root_svg::RootViewportSpec,
    extra_attrs: &[(&str, &str)],
) -> merman_render_core::Result<root_svg::RootDocument> {
    let mut root_chrome = root_svg::RootChrome::new(diagram_id, aria_roledescription);
    root_chrome.class = Some("classDiagram");
    root_chrome.extra_attrs = extra_attrs;
    root_chrome.aria_labelledby = accessibility.title.as_ref().map(|(id, _)| id.as_str());
    root_chrome.aria_describedby = accessibility
        .description
        .as_ref()
        .map(|(id, _)| id.as_str());
    root_chrome.dom.trailing_newline = false;
    root_chrome.dom.aria_attr_order = root_svg::SvgRootAriaAttrOrder::LabelledbyThenDescribedby;
    let document = root_context.write_open(out, viewport, root_chrome)?;

    if let Some((id, text)) = &accessibility.title {
        let _ = write!(
            out,
            r#"<title id="{}">{}</title>"#,
            escape_attr_display(id),
            escape_xml_display(text)
        );
        out.checkpoint()?;
    }
    if let Some((id, text)) = &accessibility.description {
        let _ = write!(
            out,
            r#"<desc id="{}">{}</desc>"#,
            escape_attr_display(id),
            escape_xml_display(text)
        );
        out.checkpoint()?;
    }

    Ok(document)
}
