use crate::svg_css::{CssResourceUrl, visit_css_resource_urls};
use std::collections::BTreeSet;

/// Terminal inventory of same-document and inline resources referenced by a sealed SVG.
///
/// Construction is private to the terminal validator. Therefore every public value is closed:
/// all referenced fragments exist in their raw-use or parsed SVG ID domain, and every
/// non-fragment render resource has already passed either the resvg-safe inline-image policy
/// or an exact renderer-owned typed-font embedding plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SvgResourceClosure {
    available_fragment_ids: Box<[String]>,
    referenced_fragment_ids: Box<[String]>,
    stylesheet_fragment_ids: Box<[String]>,
    inline_data_resources: usize,
}

impl SvgResourceClosure {
    /// Returns the union of raw-use and parsed SVG fragment IDs.
    pub fn available_fragment_ids(&self) -> &[String] {
        &self.available_fragment_ids
    }

    /// Returns the union of concrete references checked in each ID domain.
    pub fn referenced_fragment_ids(&self) -> &[String] {
        &self.referenced_fragment_ids
    }

    /// Returns conditional fragment URLs found in stylesheets.
    ///
    /// These are not closure obligations because determining whether their selectors apply would
    /// require duplicating the downstream CSS engine. Missing values fail closed to the SVG
    /// property's initial or inherited value.
    pub fn stylesheet_fragment_ids(&self) -> &[String] {
        &self.stylesheet_fragment_ids
    }

    pub const fn inline_data_resource_count(&self) -> usize {
        self.inline_data_resources
    }

    pub const fn is_closed(&self) -> bool {
        true
    }
}

#[derive(Debug, Default)]
pub(crate) struct SvgResourceClosureBuilder {
    parsed_fragment_ids: BTreeSet<String>,
    parsed_fragment_references: BTreeSet<String>,
    raw_use_fragment_ids: BTreeSet<String>,
    raw_use_fragment_references: BTreeSet<String>,
    stylesheet_fragment_ids: BTreeSet<String>,
    inline_data_resources: usize,
}

impl SvgResourceClosureBuilder {
    pub(super) fn observe_parsed_fragment_id(&mut self, id: &str) {
        self.parsed_fragment_ids.insert(id.to_owned());
    }

    pub(super) fn observe_parsed_fragment_reference(&mut self, id: &str) {
        self.parsed_fragment_references.insert(id.to_owned());
    }

    pub(super) fn observe_raw_use_fragment_id(&mut self, id: &str) {
        self.raw_use_fragment_ids.insert(id.to_owned());
    }

    pub(super) fn observe_raw_use_fragment_reference(&mut self, id: &str) {
        self.raw_use_fragment_references.insert(id.to_owned());
    }

    pub(super) fn observe_inline_data_resource(&mut self) {
        self.inline_data_resources = self.inline_data_resources.saturating_add(1);
    }

    pub(super) fn observe_inline_css_urls(&mut self, css: &str) -> Result<(), String> {
        self.observe_css_urls(css, CssReferenceScope::Concrete)
            .map(|_| ())
    }

    pub(crate) fn observe_decoded_css_url(&mut self, url: &str, scope: CssReferenceScope) -> bool {
        let url = url.trim();
        if let Some(fragment) = url
            .strip_prefix('#')
            .filter(|fragment| !fragment.is_empty())
        {
            self.observe_css_resource_url(CssResourceUrl::SameDocumentFragment(fragment), scope)
        } else if url
            .get(..5)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("data:"))
        {
            self.observe_css_resource_url(CssResourceUrl::DataScheme, scope)
        } else {
            false
        }
    }

    fn observe_css_urls(&mut self, css: &str, scope: CssReferenceScope) -> Result<bool, String> {
        let mut saw_fragment = false;
        visit_css_resource_urls(css, |url| {
            saw_fragment |= self.observe_css_resource_url(url, scope);
        })
        .map_err(|error| {
            let context = if error.is_malformed_token() {
                " survived terminal validation"
            } else {
                ""
            };
            format!("failed to inventory terminal CSS resources at {error}{context}")
        })?;
        Ok(saw_fragment)
    }

    fn observe_css_resource_url(
        &mut self,
        url: CssResourceUrl<'_>,
        scope: CssReferenceScope,
    ) -> bool {
        match url {
            CssResourceUrl::SameDocumentFragment(fragment) => {
                match scope {
                    CssReferenceScope::Concrete => self.observe_parsed_fragment_reference(fragment),
                    CssReferenceScope::ConditionalStylesheet => {
                        self.stylesheet_fragment_ids.insert(fragment.to_owned());
                    }
                }
                true
            }
            CssResourceUrl::DataScheme => {
                self.observe_inline_data_resource();
                false
            }
        }
    }

    pub(super) fn finish(self) -> Result<SvgResourceClosure, String> {
        if let Some(unresolved) = self
            .parsed_fragment_references
            .difference(&self.parsed_fragment_ids)
            .chain(
                self.raw_use_fragment_references
                    .difference(&self.raw_use_fragment_ids),
            )
            .min()
        {
            return Err(format!(
                "terminal SVG references missing same-document fragment #{unresolved}"
            ));
        }

        let mut available_fragment_ids = self.parsed_fragment_ids;
        available_fragment_ids.extend(self.raw_use_fragment_ids);
        let mut referenced_fragment_ids = self.parsed_fragment_references;
        referenced_fragment_ids.extend(self.raw_use_fragment_references);
        Ok(SvgResourceClosure {
            available_fragment_ids: available_fragment_ids
                .into_iter()
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            referenced_fragment_ids: referenced_fragment_ids
                .into_iter()
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            stylesheet_fragment_ids: self
                .stylesheet_fragment_ids
                .into_iter()
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            inline_data_resources: self.inline_data_resources,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CssReferenceScope {
    Concrete,
    ConditionalStylesheet,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg_safety::{
        CssValidationError, validate_resvg_css_declaration_list_with_checkpoints,
        validate_resvg_css_stylesheet_with_checkpoints,
    };

    #[test]
    fn terminal_css_inventory_matches_the_independent_token_scan() {
        let declarations = r##"--paint: nested(u\72l( '#p\61 int' )); --data:URL(DaTa:image/png;base64,AAAA); content:'url(#quoted)'; /* url(#comment) */"##;
        let stylesheet = format!(
            r##"<!-- @supports (fill:url(#conditional)) {{ .node:is([data-value="url(#selector)"]) {{ {declarations} }} }} -->"##
        );
        let at_depth_limit = format!("--paint:{}url(#paint){}", "f(".repeat(64), ")".repeat(64));
        for (css, scope) in [
            (
                stylesheet.as_str(),
                CssReferenceScope::ConditionalStylesheet,
            ),
            (declarations, CssReferenceScope::Concrete),
            (&at_depth_limit, CssReferenceScope::Concrete),
        ] {
            let mut expected = SvgResourceClosureBuilder::default();
            let mut observed = SvgResourceClosureBuilder::default();
            expected.observe_parsed_fragment_id("paint");
            observed.observe_parsed_fragment_id("paint");
            let saw_fragment = expected.observe_css_urls(css, scope).unwrap();
            let result = observed.validate_css_urls(css, scope, &mut || Ok::<(), ()>(()));
            assert!(
                matches!(result, Ok(value) if value == saw_fragment),
                "{css}"
            );
            assert_eq!(
                expected.finish().unwrap(),
                observed.finish().unwrap(),
                "{css}"
            );
        }
    }

    #[test]
    fn terminal_css_keeps_validation_errors_ahead_of_resource_inventory() {
        let over_limit = format!("--paint:{}url(#missing){}", "f(".repeat(65), ")".repeat(65));
        for (css, scope) in [
            (
                ".a{fill:url(#missing);opacity:var(--o)}",
                CssReferenceScope::ConditionalStylesheet,
            ),
            (
                "fill:url(#missing);opacity:var(--o)",
                CssReferenceScope::Concrete,
            ),
            (&over_limit, CssReferenceScope::Concrete),
        ] {
            let mut checkpoint = || Ok::<(), ()>(());
            let mut builder = SvgResourceClosureBuilder::default();
            let expected = match scope {
                CssReferenceScope::Concrete => {
                    validate_resvg_css_declaration_list_with_checkpoints(css, &mut checkpoint)
                }
                CssReferenceScope::ConditionalStylesheet => {
                    validate_resvg_css_stylesheet_with_checkpoints(css, &mut checkpoint)
                }
            };
            let actual = builder.validate_css_urls(css, scope, &mut checkpoint);
            assert!(
                matches!(
                    (expected, actual),
                    (Err(CssValidationError::Invalid(before)), Err(CssValidationError::Invalid(after))) if before == after
                ),
                "{css}"
            );
        }
    }

    #[test]
    fn css_inventory_handles_quoted_unquoted_and_nested_urls() {
        let mut resources = SvgResourceClosureBuilder::default();
        resources
            .observe_inline_css_urls(
                ".node{fill:url(#paint);filter:drop-shadow(0 0 2px url('#glow'));--asset:url(data:image/png;base64,AAAA)}",
            )
            .unwrap();
        resources.observe_parsed_fragment_id("paint");
        resources.observe_parsed_fragment_id("glow");

        let closure = resources.finish().unwrap();
        assert_eq!(closure.referenced_fragment_ids(), &["glow", "paint"]);
        assert_eq!(closure.inline_data_resource_count(), 1);
    }

    #[test]
    fn css_inventory_reports_nested_failure_before_parser_unwinds() {
        let mut resources = SvgResourceClosureBuilder::default();
        let error = resources
            .observe_inline_css_urls(".node{\nfill:drop-shadow(url(\"paint\" extra));\n}")
            .unwrap_err();

        assert_eq!(
            error,
            "failed to inventory terminal CSS resources at line 1, column 29: unexpected token"
        );
    }

    #[test]
    fn css_inventory_retains_its_explicit_nesting_limit() {
        let css = format!("{}url(#paint){}", "f(".repeat(64), ")".repeat(64));
        let mut resources = SvgResourceClosureBuilder::default();
        resources.observe_inline_css_urls(&css).unwrap();
        resources.observe_parsed_fragment_id("paint");
        assert_eq!(
            resources.finish().unwrap().referenced_fragment_ids(),
            &["paint"]
        );

        let mut resources = SvgResourceClosureBuilder::default();
        let error = resources
            .observe_inline_css_urls(&format!("f({css})"))
            .unwrap_err();
        assert!(
            error.ends_with("CSS resource nesting exceeds 64"),
            "{error}"
        );
    }

    #[test]
    fn unresolved_fragment_cannot_become_a_closed_resource_artifact() {
        let mut resources = SvgResourceClosureBuilder::default();
        resources.observe_parsed_fragment_reference("missing");

        assert_eq!(
            resources.finish().unwrap_err(),
            "terminal SVG references missing same-document fragment #missing"
        );
    }

    #[test]
    fn stylesheet_fragment_urls_do_not_require_selector_matching() {
        let mut resources = SvgResourceClosureBuilder::default();
        resources
            .observe_css_urls(
                ".optional{fill:url(#family-gradient)}",
                CssReferenceScope::ConditionalStylesheet,
            )
            .unwrap();

        let closure = resources.finish().unwrap();
        assert_eq!(closure.stylesheet_fragment_ids(), &["family-gradient"]);
        assert!(closure.referenced_fragment_ids().is_empty());
    }
}
