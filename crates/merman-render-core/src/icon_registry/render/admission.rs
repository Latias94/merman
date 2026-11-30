//! Admission for the assembled icon SVG, during its existing terminal XML walk.

mod css;

use super::super::xml::{is_idref_list_attribute, is_url_value_attribute, scoped_id_prefix};
use super::super::{IconIdScope, ParsedIconBody};
use crate::{
    Error, Result,
    svg_safety::inline_raster_url,
    svg_xml::{SvgXmlVisitor, visit_well_formed_svg_with_controls},
    xml_namespace::XLINK_NAMESPACE,
};
use data_url::forgiving_base64::DecodeError;
use quick_xml::name::ResolveResult;
use std::borrow::Cow;

pub(super) fn validate_icon_svg(
    svg: &str,
    body: &ParsedIconBody,
    scope: IconIdScope,
    checkpoint: &mut dyn FnMut() -> Result<()>,
    check_structure: &mut dyn FnMut(usize, usize) -> Result<()>,
) -> Result<()> {
    // Each declaration is both an element and an ID edit. The precharged edit work also
    // bounds this temporary table, which stays empty for icons without an ID plan.
    let mut visitor = IconSvgAdmission {
        ids: LocalIds::new(scope, body.element_count().min(body.edit_count()))?,
    };
    visit_well_formed_svg_with_controls(svg, checkpoint, check_structure, &mut visitor)?;
    visitor.ids.validate_references()
}

struct IconSvgAdmission {
    ids: LocalIds,
}

impl SvgXmlVisitor for IconSvgAdmission {
    type Attributes<'xml> = (&'xml str, Option<&'static str>);
    type Element = Option<&'static str>;

    fn begin<'xml>(
        &mut self,
        local_name: &'xml str,
        is_svg: bool,
    ) -> Option<Self::Attributes<'xml>> {
        Some((
            local_name,
            (!(is_svg && is_icon_element(local_name)))
                .then_some("icon SVG contains an unsupported element"),
        ))
    }

    fn attribute<'xml>(
        &mut self,
        attributes: &mut Self::Attributes<'xml>,
        namespace: ResolveResult<'_>,
        name: &str,
        value: Cow<'xml, str>,
        checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        let (element, violation) = attributes;
        if violation.is_some() {
            return Ok(());
        }
        // Match local names across namespaces while admitting only SVG and XLink hrefs.
        *violation = match name {
            "id" if matches!(namespace, ResolveResult::Unbound) => (!self.ids.declare(&value))
                .then_some("icon SVG contains an unscoped or duplicate id"),
            "href" => (!admit_href(element, namespace, &value, &mut self.ids, checkpoint)?)
                .then_some("icon SVG references a resource outside its image or fragment policy"),
            "action" | "attributionsrc" | "base" | "cite" | "data" | "formaction" | "ping"
            | "poster" | "src" | "srcset" | "target" => {
                Some("icon SVG contains an unsupported resource or navigation attribute")
            }
            name if name == "style" || is_url_value_attribute(name) => {
                (!css::admit(&value, name == "style", &mut self.ids, checkpoint)?)
                    .then_some("icon SVG contains CSS outside its local paint policy")
            }
            name if matches!(namespace, ResolveResult::Unbound)
                && is_idref_list_attribute(name) =>
            {
                for (index, target) in value.split_ascii_whitespace().enumerate() {
                    if index.is_multiple_of(256) {
                        checkpoint()?;
                    }
                    self.ids.reference(target);
                }
                None
            }
            name if name
                .get(..2)
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case("on")) =>
            {
                Some("icon SVG contains an event attribute")
            }
            _ => None,
        };
        Ok(())
    }

    fn finish(&mut self, (_, violation): Self::Attributes<'_>) -> Self::Element {
        violation
    }

    fn element(&mut self, violation: Self::Element, _depth: usize) -> Result<()> {
        if let Some(message) = violation {
            return Err(Error::invalid_icon_output(message));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum IdState {
    Unseen,
    Referenced,
    Declared,
}

struct LocalIds {
    prefix: String,
    states: Vec<IdState>,
    pending: usize,
    unscoped_reference: bool,
}

impl LocalIds {
    fn new(scope: IconIdScope, max_ids: usize) -> Result<Self> {
        let mut states = Vec::new();
        states
            .try_reserve_exact(max_ids)
            .map_err(|_| Error::icon_processing("icon SVG ID validation allocation failed"))?;
        states.resize(max_ids, IdState::Unseen);
        Ok(Self {
            prefix: if max_ids == 0 {
                String::new()
            } else {
                scoped_id_prefix(scope)
            },
            states,
            pending: 0,
            unscoped_reference: false,
        })
    }

    fn slot(&mut self, id: &str) -> Option<&mut IdState> {
        if self.states.is_empty() {
            return None;
        }
        let index = id.strip_prefix(self.prefix.as_str())?;
        if index.starts_with('+') || (index.len() > 1 && index.starts_with('0')) {
            return None;
        }
        self.states.get_mut(index.parse::<usize>().ok()?)
    }

    fn declare(&mut self, id: &str) -> bool {
        let Some(state) = self.slot(id) else {
            return false;
        };
        match std::mem::replace(state, IdState::Declared) {
            IdState::Unseen => true,
            IdState::Referenced => {
                self.pending -= 1;
                true
            }
            IdState::Declared => false,
        }
    }

    fn reference(&mut self, target: &str) {
        if let Some(state) = self.slot(target) {
            if matches!(state, IdState::Unseen) {
                *state = IdState::Referenced;
                self.pending += 1;
            }
        } else {
            self.unscoped_reference = true;
        }
    }

    fn reference_fragment(&mut self, value: &str) -> bool {
        let Some(target) = value
            .trim_ascii()
            .strip_prefix('#')
            .filter(|id| !id.is_empty())
        else {
            return false;
        };
        self.reference(target);
        true
    }

    fn validate_references(&self) -> Result<()> {
        // Forward references can resolve anywhere in the sanitized icon. A declaration in
        // the source or in the enclosing diagram cannot resolve a reference here.
        if self.unscoped_reference || self.pending != 0 {
            return Err(Error::invalid_icon_output(
                "icon SVG contains a reference without a declaration in its local scope",
            ));
        }
        Ok(())
    }
}

fn is_icon_element(name: &str) -> bool {
    matches!(
        name,
        "svg"
            | "g"
            | "defs"
            | "desc"
            | "title"
            | "metadata"
            | "switch"
            | "symbol"
            | "use"
            | "circle"
            | "ellipse"
            | "line"
            | "path"
            | "polygon"
            | "polyline"
            | "rect"
            | "text"
            | "textPath"
            | "tspan"
            | "image"
            | "clipPath"
            | "mask"
            | "marker"
            | "pattern"
            | "linearGradient"
            | "radialGradient"
            | "stop"
            | "filter"
            | "feBlend"
            | "feColorMatrix"
            | "feComponentTransfer"
            | "feComposite"
            | "feConvolveMatrix"
            | "feDiffuseLighting"
            | "feDisplacementMap"
            | "feDistantLight"
            | "feDropShadow"
            | "feFlood"
            | "feFuncA"
            | "feFuncB"
            | "feFuncG"
            | "feFuncR"
            | "feGaussianBlur"
            | "feImage"
            | "feMerge"
            | "feMergeNode"
            | "feMorphology"
            | "feOffset"
            | "fePointLight"
            | "feSpecularLighting"
            | "feSpotLight"
            | "feTile"
            | "feTurbulence"
    )
}

fn admit_href(
    element: &str,
    namespace: ResolveResult<'_>,
    value: &str,
    ids: &mut LocalIds,
    checkpoint: &mut dyn FnMut() -> Result<()>,
) -> Result<bool> {
    if !matches!(namespace, ResolveResult::Unbound)
        && !matches!(namespace, ResolveResult::Bound(ns) if ns.as_ref() == XLINK_NAMESPACE)
    {
        return Ok(false);
    }
    if matches!(
        element,
        "feImage" | "filter" | "linearGradient" | "pattern" | "radialGradient" | "textPath" | "use"
    ) && ids.reference_fragment(value)
    {
        return Ok(true);
    }
    if !matches!(element, "image" | "feImage") {
        return Ok(false);
    }

    // The XML visitor already decoded this value. Use the raster parser on those bytes directly.
    checkpoint()?;
    let raster = inline_raster_url(value);
    checkpoint()?;
    let Some(raster) = raster else {
        return Ok(false);
    };
    let mut decoded_bytes = 0;
    let decoded = raster.decode(|chunk| {
        let previous = decoded_bytes;
        decoded_bytes += chunk.len();
        if previous / 4096 != decoded_bytes / 4096 {
            checkpoint()?;
        }
        Ok(())
    });
    checkpoint()?;
    match decoded {
        Ok(_) => Ok(decoded_bytes != 0),
        Err(DecodeError::InvalidBase64(_)) => Ok(false),
        Err(DecodeError::WriteError(error)) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon_registry::icon_id_scope_for_test;
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy};
    use crate::svg_xml::visit_well_formed_svg_with_controls;
    use merman_model::{OperationControl, OperationPhase};

    #[test]
    fn terminal_icon_grammar_rejects_non_paint_elements() {
        for body in [
            "<a/>",
            "<animate/>",
            "<style>.shape { fill: currentColor }</style>",
            "<foreignObject/>",
        ] {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg">{body}</svg>"#);
            assert!(matches!(
                visit_well_formed_svg_with_controls(
                    &svg,
                    &mut || Ok(()),
                    &mut |_, _| Ok(()),
                    &mut IconSvgAdmission {
                        ids: LocalIds::new(icon_id_scope_for_test("icon-scope"), 0).unwrap(),
                    },
                ),
                Err(Error::InvalidIconOutput { .. })
            ));
        }
    }

    #[test]
    fn icon_paint_probe_preserves_nested_checkpoint_error() {
        let control = OperationControl::new();
        control.cancel_after_checkpoints(2);
        let meter = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control,
        );
        let result = css::admit(
            "stroke-width:calc(1 + 2)",
            true,
            &mut LocalIds::new(icon_id_scope_for_test("icon-scope"), 0).unwrap(),
            &mut || {
                meter
                    .checkpoint(OperationPhase::Postprocess)
                    .map_err(Into::into)
            },
        );
        let Err(Error::Cancelled(error)) = result else {
            panic!("icon paint admission must return the operation terminal");
        };
        assert_eq!(error.phase, OperationPhase::Postprocess);
        assert!(meter.checkpoint(OperationPhase::Emit).is_err());
    }
}
