use std::borrow::Cow;

use merman_model::family::DiagramFamilyId;
use quick_xml::name::ResolveResult;

use super::{
    LEGACY_NATIVE_ATTRIBUTE, NATIVE_ATTRIBUTE, NativeMathFallbackPolicy,
    PREPARED_MATH_FALLBACK_ATTRIBUTE, PREPARED_MATH_OCCURRENCE_ATTRIBUTE,
    PreparedMathEvidenceLease, projection_error,
};
use crate::Result;
use crate::resources::OperationWorkMeter;
use crate::svg_xml::{SvgXmlVisitor, visit_well_formed_svg_with_controls};

pub fn fallback_unavailable_math<'a>(
    svg: Cow<'a, str>,
    evidence: Option<&PreparedMathEvidenceLease>,
    work: &OperationWorkMeter,
    policy: NativeMathFallbackPolicy,
) -> Result<(Cow<'a, str>, usize)> {
    if evidence.is_some_and(|evidence| {
        evidence
            .entries()
            .iter()
            .any(|entry| entry.projection_fingerprint().is_none())
    }) {
        return Err(projection_error(
            "prepared math requires compiled SVG math projection",
        ));
    }
    super::legacy_fallback::fallback_legacy_math(svg, work, policy)
}

/// Checks the math projection boundary when the native projector is not compiled.
pub fn project_prepared_math_with_checkpoints(
    svg: &str,
    family_id: Option<DiagramFamilyId>,
    evidence: Option<&PreparedMathEvidenceLease>,
    checkpoint: &mut impl FnMut() -> Result<()>,
) -> Result<String> {
    let mut claims = MathProjectionClaims::default();
    visit_well_formed_svg_with_controls(svg, checkpoint, &mut |_, _| Ok(()), &mut claims)?;
    if claims.browser_only {
        return Err(projection_error(
            "browser-only math has no renderer-owned native projection",
        ));
    }
    if claims.declined_fallback {
        return Err(projection_error(
            "prepared-math occurrence is marked native-unavailable",
        ));
    }
    let evidence = evidence.filter(|evidence| !evidence.is_empty());
    if claims.prepared_browser {
        if !matches!(
            family_id,
            Some(
                DiagramFamilyId::FLOWCHART
                    | DiagramFamilyId::AGENTFLOW
                    | DiagramFamilyId::SWIMLANE
                    | DiagramFamilyId::SEQUENCE
                    | DiagramFamilyId::USECASE
                    | DiagramFamilyId::CLASS
                    | DiagramFamilyId::MINDMAP
            )
        ) {
            return Err(projection_error(
                "prepared math requires renderer-owned family metadata",
            ));
        }
        if evidence.is_none() {
            return Err(projection_error(
                "prepared math requires renderer-owned occurrence evidence",
            ));
        }
    }
    if let Some(evidence) = evidence {
        evidence
            .validate_unique_occurrences()
            .map_err(projection_error)?;
        if claims.prepared_browser_unavailable {
            return Err(projection_error(
                "native projection is unavailable for a prepared browser math occurrence",
            ));
        }
        if !claims.prepared_browser {
            if evidence
                .entries()
                .iter()
                .any(|entry| entry.projection_fingerprint().is_none())
            {
                return Err(projection_error(
                    "prepared-math occurrence is marked native-unavailable",
                ));
            }
            if !claims.occurrence_marker {
                return Err(projection_error(
                    "prepared-math evidence has no terminal occurrence marker",
                ));
            }
        }
        return Err(projection_error(
            "prepared math requires compiled SVG math projection",
        ));
    }
    Ok(svg.to_owned())
}

#[derive(Default)]
struct MathProjectionClaims {
    browser_only: bool,
    prepared_browser: bool,
    prepared_browser_unavailable: bool,
    declined_fallback: bool,
    occurrence_marker: bool,
}

impl SvgXmlVisitor for MathProjectionClaims {
    type Attributes<'xml> = ();
    type Element = ();

    fn begin<'xml>(
        &mut self,
        _local_name: &'xml str,
        _is_svg: bool,
    ) -> Option<Self::Attributes<'xml>> {
        Some(())
    }

    fn attribute<'xml>(
        &mut self,
        _attributes: &mut (),
        namespace: ResolveResult<'_>,
        local_name: &str,
        value: Cow<'xml, str>,
        _checkpoint: &mut dyn FnMut() -> Result<()>,
    ) -> Result<()> {
        if matches!(namespace, ResolveResult::Unbound) {
            self.browser_only |= local_name == LEGACY_NATIVE_ATTRIBUTE && value == "unavailable";
            self.prepared_browser |= local_name == NATIVE_ATTRIBUTE;
            self.prepared_browser_unavailable |= local_name == NATIVE_ATTRIBUTE && value != "v1";
            self.declined_fallback |= local_name == PREPARED_MATH_FALLBACK_ATTRIBUTE;
            self.occurrence_marker |= local_name == PREPARED_MATH_OCCURRENCE_ATTRIBUTE;
        }
        Ok(())
    }

    fn finish(&mut self, _attributes: ()) {}

    fn element(&mut self, _element: (), _depth: usize) -> Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::RenderResourcePolicy;

    #[test]
    fn serialized_math_geometry_and_namespaced_marker_attributes_are_inert() {
        let svg = concat!(
            r#"<svg xmlns:host="urn:host">"#,
            r#"<use data-merman-prepared-math-occurrence="serialized"/>"#,
            r#"<g host:data-merman-prepared-math-native="v1"/>"#,
            "</svg>",
        );
        let output =
            project_prepared_math_with_checkpoints(svg, None, None, &mut || Ok(())).unwrap();
        assert_eq!(output, svg);
    }

    #[test]
    fn browser_only_and_prepared_math_claims_still_require_renderer_evidence() {
        for (attribute, reason) in [
            (
                r#"data-merman-math-native="unavail&#97;ble""#,
                "browser-only math has no renderer-owned native projection",
            ),
            (
                r#"data-merman-prepared-math-native="v1""#,
                "prepared math requires renderer-owned occurrence evidence",
            ),
        ] {
            let svg = format!("<svg><g {attribute}/></svg>");
            let error = project_prepared_math_with_checkpoints(
                &svg,
                Some(DiagramFamilyId::FLOWCHART),
                None,
                &mut || Ok(()),
            )
            .unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[test]
    fn disabled_fallback_fails_closed_on_glyph_only_legacy_math_and_respects_namespaces() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let glyph_only = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="40" height="20">"#,
            r#"<div xmlns="http://www.w3.org/1999/xhtml"><span data-merman-math-native="unavail&#97;ble">"#,
            r#"<svg><title>ignored</title><path d="M0 0h10"/></svg></span></div>"#,
            r#"</foreignObject></svg>"#,
        );
        let error = fallback_unavailable_math(
            Cow::Borrowed(glyph_only),
            None,
            &work,
            NativeMathFallbackPolicy::FallbackToSourceText,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("no readable source-text fallback"),
            "{error}"
        );

        let readable = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject width="40" height="20">"#,
            r#"<div xmlns="http://www.w3.org/1999/xhtml" data-merman-math-native="unavail&#97;ble">x^2</div>"#,
            r#"</foreignObject></svg>"#,
        );
        let (out, residual) = fallback_unavailable_math(
            Cow::Borrowed(readable),
            None,
            &work,
            NativeMathFallbackPolicy::FallbackToSourceText,
        )
        .unwrap();
        assert_eq!(residual, 1);
        assert!(!out.contains("data-merman-math-native"));
        assert!(out.contains("x^2"));

        let with_switch = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg"><switch><foreignObject width="40" height="20">"#,
            r#"<div xmlns="http://www.w3.org/1999/xhtml"><span data-merman-math-native="unavailable">"#,
            r#"<svg><path d="M0 0h10"/></svg></span></div>"#,
            r#"</foreignObject><text>fallback</text></switch></svg>"#,
        );
        let (out, residual) = fallback_unavailable_math(
            Cow::Borrowed(with_switch),
            None,
            &work,
            NativeMathFallbackPolicy::FallbackToSourceText,
        )
        .unwrap();
        assert_eq!(residual, 1);
        assert!(!out.contains("data-merman-math-native"));
        assert!(out.contains("<text>fallback</text>"));

        let namespaced = concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:host="urn:host">"#,
            r#"<g host:data-merman-math-native="unavailable"/>"#,
            r#"</svg>"#,
        );
        let (out, residual) = fallback_unavailable_math(
            Cow::Borrowed(namespaced),
            None,
            &work,
            NativeMathFallbackPolicy::FallbackToSourceText,
        )
        .unwrap();
        assert_eq!(residual, 0);
        assert_eq!(out.as_ref(), namespaced);
    }

    #[test]
    fn legacy_math_requires_renderable_text_and_accepts_a_marked_switch_branch() {
        super::super::check_legacy_math_fallback_renderable_text();
    }
}
