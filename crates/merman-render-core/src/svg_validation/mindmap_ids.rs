use quick_xml::{Reader, events::Event};
use std::borrow::Cow;
use std::ops::Range;

use super::SvgValidation;
use crate::svg_scan::checkpoint_loop;
use crate::svg_xml::{SVG_NAMESPACE, inline_projection::InlineXml};
use crate::{Error, Result};

impl SvgValidation<'_> {
    /// Removes Mermaid's redundant background ID from renderer-certified Mindmap SVG.
    ///
    /// The caller supplies the trusted family identity before embedding admission.
    pub fn normalize_mindmap_ids_for_embedding<'a>(
        self,
        svg: Cow<'a, str>,
    ) -> Result<Cow<'a, str>> {
        self.checkpoint()?;
        let document = InlineXml::read(&svg, false).map_err(normalization_error)?;
        let mut removed = Vec::new();
        let mut elements = document.elements().peekable();
        for ordinal in 0..=document.last_document_ordinal() {
            checkpoint_loop(ordinal, &mut || self.checkpoint())?;
            let Some(node) = elements.next_if(|node| node.document_ordinal() == ordinal) else {
                continue;
            };
            if node.namespace() != Some(SVG_NAMESPACE)
                || node.name() != "path"
                || !node
                    .first_attribute_with_local_name("class")
                    .is_some_and(|classes| {
                        classes
                            .split_ascii_whitespace()
                            .any(|class| class == "node-bkg")
                    })
            {
                continue;
            }
            let Some(parent) = node.parent() else {
                continue;
            };
            if parent.namespace() != Some(SVG_NAMESPACE) || parent.name() != "g" {
                continue;
            }
            let classes = parent
                .first_attribute_with_local_name("class")
                .unwrap_or_default();
            if !classes
                .split_ascii_whitespace()
                .any(|class| class == "node")
                || !classes
                    .split_ascii_whitespace()
                    .any(|class| class == "mindmap-node")
            {
                continue;
            }
            if let Some(id) = node.attribute(None, "id")
                && parent.first_attribute_with_local_name("id") == Some(id)
            {
                removed.push(raw_id_range(&svg, node.range())?);
            }
        }
        drop(elements);
        if removed.is_empty() {
            return Ok(svg);
        }
        self.checkpoint()?;
        let mut output = String::with_capacity(svg.len());
        let mut cursor = 0;
        for (index, range) in removed.into_iter().enumerate() {
            checkpoint_loop(index, &mut || self.checkpoint())?;
            output.push_str(&svg[cursor..range.start]);
            cursor = range.end;
        }
        output.push_str(&svg[cursor..]);
        self.checkpoint()?;
        Ok(Cow::Owned(output))
    }
}

fn normalization_error(message: impl Into<String>) -> Error {
    Error::svg_postprocess("normalize-embedding-ids", message)
}

fn raw_id_range(svg: &str, element_range: Range<usize>) -> Result<Range<usize>> {
    let missing_id = || normalization_error("missing source range for the matched Mindmap id");
    let source = svg.get(element_range).ok_or_else(missing_id)?;
    let mut reader = Reader::from_str(source);
    let (Event::Start(tag) | Event::Empty(tag)) = reader
        .read_event()
        .map_err(|error| normalization_error(error.to_string()))?
    else {
        return Err(missing_id());
    };
    let attribute = tag
        .try_get_attribute("id")
        .map_err(|error| normalization_error(error.to_string()))?
        .ok_or_else(missing_id)?;
    let Cow::Borrowed(value) = attribute.value else {
        return Err(missing_id());
    };
    let base = svg.as_ptr() as usize;
    let start = attribute.key.into_inner().as_ptr() as usize - base;
    let end = value.as_ptr() as usize - base + value.len() + 1;
    Ok(start..end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use merman_model::{OperationControl, OperationPhase};

    fn normalize_with_control<'a>(
        source: Cow<'a, str>,
        control: OperationControl,
    ) -> Result<Cow<'a, str>> {
        let meter =
            OperationWorkMeter::new_with_control(RenderResourcePolicy::trusted_native(), control);
        SvgValidation::new(&meter).normalize_mindmap_ids_for_embedding(source)
    }

    fn normalize(source: Cow<'_, str>) -> Result<Cow<'_, str>> {
        normalize_with_control(source, OperationControl::new())
    }

    #[test]
    fn normalized_names_and_values_select_exact_source_attribute_ranges() {
        let prefix = concat!(
            "\u{feff}<?xml version='1.0'?>\r\n<!--甲 > -->\r\n",
            "<svg xmlns='http://www.w3.org/2000/svg' ",
            "xmlns:s='http://www.w3.org/2000/sv&#x67;' xmlns:o='urn:other'>",
            "<s:g class='extra&#x9;mindmap-node\r\nnode' id='é&#x20;🙂'>",
            "<s:path o:id='untouched' data-note='漢字 >' "
        );
        let between = concat!(
            "\t class='extra&#32;node-b&#107;g' />",
            "<late:path class='node-bkg' "
        );
        let after_prefixed = concat!(
            " xmlns:late='http://www.w3.org/2000/&#115;vg'>",
            "<!--body stays--></late:path></s:g>",
            "<g class='node mindmap-node' id=''>",
            "<path class='node-bkg' id='' xmlns=''/>",
            "<path class='node-bkg' "
        );
        let suffix = " /></g></svg>\r\n";
        let svg = [
            prefix,
            "id\t = \r\n 'é\r\n🙂'",
            between,
            "id = \"é&#32;🙂\"",
            after_prefixed,
            "id=''",
            suffix,
        ]
        .concat();
        let expected = [prefix, between, after_prefixed, suffix].concat();
        let repaired = normalize(Cow::Borrowed(&svg)).unwrap();
        assert!(matches!(repaired, Cow::Owned(actual) if actual == expected));
    }

    #[test]
    fn classes_and_parent_id_take_the_first_local_name_in_source_order() {
        let prefix = concat!(
            "<svg xmlns='http://www.w3.org/2000/svg' xmlns:o='urn:other'>",
            "<g o:class='node mindmap-node' class='ignored' xml:id='n' id='other'>",
            "<path o:class='node-bkg' class='ignored' xml:id='keep' "
        );
        let suffix = concat!(
            "/><path class='ignored' o:class='node-bkg' id='n'/>",
            "<path class='node-bkg' xml:id='n'/>",
            "<path class='node-bkg' id='other'/></g>",
            "<g class='ignored' o:class='node mindmap-node' id='n'>",
            "<path class='node-bkg' id='n'/></g></svg>"
        );
        let svg = [prefix, "id='n'", suffix].concat();
        let expected = [prefix, suffix].concat();
        let repaired = normalize(Cow::Borrowed(&svg)).unwrap();
        assert!(matches!(repaired, Cow::Owned(actual) if actual == expected));
    }

    #[test]
    fn nonmatching_names_parents_classes_and_ids_retain_the_input_cow() {
        let svg = concat!(
            "<svg xmlns='http://www.w3.org/2000/svg' xmlns:o='urn:other'>",
            "<g class='mindmap-node node' id='n'>",
            "<path class='node-bkg' id='n' xmlns=''/>",
            "<o:path class='node-bkg' id='n'/>",
            "<g><path class='node-bkg' id='n'/></g>",
            "<path o:class='unrelated' id='n'/>",
            "<path class='node-bkg' o:id='n'/>",
            "<path class='node-bkg-extra' id='n'/>",
            "<path class='node-bkg' id='n '/></g>",
            "<o:g class='node mindmap-node' id='n'><path class='node-bkg' id='n'/></o:g>",
            "<g class='node mindmap-node'><path class='node-bkg' id='n'/></g>",
            "<g id='n'><path class='node-bkg' id='n'/></g>",
            "<g class='node mindmap-nodes' id='n'><path class='node-bkg' id='n'/></g>",
            "</svg>"
        );
        let borrowed = normalize(Cow::Borrowed(svg)).unwrap();
        assert!(matches!(borrowed, Cow::Borrowed(actual) if std::ptr::eq(actual, svg)));
        let owned = svg.to_owned();
        let address = owned.as_ptr();
        let retained = normalize(Cow::Owned(owned)).unwrap();
        assert!(matches!(retained, Cow::Owned(actual) if actual.as_ptr() == address));
    }

    #[test]
    fn invalid_xml_after_a_match_is_not_repaired() {
        let prefix = concat!(
            "<svg xmlns='http://www.w3.org/2000/svg' xmlns:a='urn:svg' xmlns:b='urn:&#115;vg'>",
            "<g class='node mindmap-node' id='n'><path class='node-bkg' id='n'/></g>"
        );
        for suffix in ["</svg><", "<rect a:k='1' b:k='2'/></svg>"] {
            let svg = [prefix, suffix].concat();
            let control = OperationControl::new();
            control.cancel_after_checkpoints(1);
            let error = normalize_with_control(Cow::Borrowed(&svg), control).unwrap_err();
            assert!(
                matches!(error, Error::SvgPostprocess { pass, .. } if pass == "normalize-embedding-ids")
            );
        }
    }

    #[test]
    fn checkpoint_batches_include_the_synthetic_root_and_non_element_slots() {
        let svg = [
            "<svg xmlns='http://www.w3.org/2000/svg'>",
            &"<!--gap-->".repeat(316),
            "text&amp;<![CDATA[]]><![CDATA[tail]]>end<g/></svg>",
        ]
        .concat();
        let control = OperationControl::new();
        control.cancel_after_checkpoints(6);
        let retained = normalize_with_control(Cow::Borrowed(&svg), control).unwrap();
        assert!(matches!(retained, Cow::Borrowed(actual) if std::ptr::eq(actual, svg.as_str())));

        let svg = [svg.as_str(), "<?tail done?>"].concat();
        let control = OperationControl::new();
        control.cancel_after_checkpoints(6);
        let error = normalize_with_control(Cow::Borrowed(&svg), control).unwrap_err();
        assert!(
            matches!(error, Error::Cancelled(cancelled) if cancelled.phase == OperationPhase::Postprocess)
        );
    }

    #[test]
    fn entry_cancellation_remains_a_postprocess_error() {
        let control = OperationControl::new();
        control.cancel();
        let error = normalize_with_control(Cow::Borrowed("<"), control).unwrap_err();
        assert!(
            matches!(error, Error::Cancelled(cancelled) if cancelled.phase == OperationPhase::Postprocess)
        );
    }
}
