use std::borrow::Cow;

use merman_model::family::DiagramFamilyId;
use quick_xml::name::ResolveResult;

use super::{
    LEGACY_NATIVE_ATTRIBUTE, NATIVE_ATTRIBUTE, PREPARED_MATH_OCCURRENCE_ATTRIBUTE,
    PreparedMathEvidenceLease, projection_error,
};
use crate::Result;
use crate::svg_xml::{SvgXmlVisitor, visit_well_formed_svg_with_controls};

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
    let evidence = evidence.filter(|evidence| !evidence.is_empty());
    if claims.prepared_browser {
        if !matches!(
            family_id,
            Some(
                DiagramFamilyId::FLOWCHART | DiagramFamilyId::SWIMLANE | DiagramFamilyId::SEQUENCE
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
}
