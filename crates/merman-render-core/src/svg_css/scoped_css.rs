use super::css_override::{CssOverridePolicy, strip_css_important};
use super::postprocess::PostprocessWork;
use super::{decode_mermaid_css_hash_placeholders, escape_css_identifier};
use crate::resources::{OperationWorkMeter, ResourceLimitId};
use crate::svg_scan::{
    CssXmlLocation, SvgTag, SvgTagScanner, XmlCssSource, checkpoint_loop, end_tag_name,
    extract_quoted_attr_with_checkpoints, next_svg_quoted_attr_with_checkpoints, start_tag_name,
    trim_with_checkpoints,
};
use crate::svg_xml::{SVG_NAMESPACE, validate_well_formed_svg_with_controls};
use crate::xml::strip_forbidden_xml_1_0_chars_cow_with_checkpoints;
use crate::{Error, Result};
use merman_model::OperationPhase;

use std::borrow::Cow;
use std::collections::HashSet;

mod rewrite;

const STYLE_OPEN: &str = r#"style data-merman-postprocess="scoped-css">"#;
const STYLE_CLOSE: &str = "style>";

/// Scopes and inserts CSS using the original SVG document and operation meter.
/// Validates the changed XML before returning it to the caller.
pub fn apply_scoped_css<'a>(
    svg: Cow<'a, str>,
    css: &str,
    svg_id: Option<&str>,
    override_policy: CssOverridePolicy,
    merge_into_existing_style: bool,
    work_meter: &OperationWorkMeter,
) -> Result<Cow<'a, str>> {
    let execution = PostprocessWork(work_meter);
    execution.checkpoint()?;
    let mut checkpoint = || execution.checkpoint();
    if trim_with_checkpoints(css, &mut checkpoint)?.is_empty() {
        return Ok(svg);
    }

    let base = match override_policy {
        CssOverridePolicy::Preserve => svg,
        CssOverridePolicy::StripExistingImportant => strip_css_important(svg, work_meter)?,
    };
    let css = decode_mermaid_css_hash_placeholders(css, &mut checkpoint)?;
    // CSS tokens must be read after removing scalars that the XML writer would discard.
    let css = strip_forbidden_xml_1_0_chars_cow_with_checkpoints(css, &mut checkpoint)?;
    let plan = InjectionPlan::locate(base.as_ref(), merge_into_existing_style, execution)?;
    let scope = css_scope(svg_id, plan.root, execution)?;

    let fixed_svg_bytes = plan
        .projected_svg_bytes(base.len(), 0)
        .ok_or_else(|| execution.svg_byte_count_overflow())?;
    execution.preflight_svg_byte_count(fixed_svg_bytes)?;
    execution.checkpoint()?;

    let max_svg_bytes = execution
        .0
        .policy()
        .value(ResourceLimitId::MaxSvgBytes)
        .unwrap_or(usize::MAX);
    let initial_capacity = fixed_svg_bytes.saturating_add(css.len()).min(max_svg_bytes);
    let mut output = String::new();
    output.try_reserve(initial_capacity).map_err(|error| {
        Error::svg_postprocess(
            "scoped-css",
            format!("failed to allocate scoped SVG: {error}"),
        )
    })?;
    if plan.location == InjectionLocation::ExpandRoot {
        output.push_str(&base[..plan.insertion - 2]);
        output.push('>');
    } else {
        output.push_str(&base[..plan.insertion]);
    }
    if plan.location == InjectionLocation::Merge {
        output.push_str(plan.separator);
    } else {
        output.push('<');
        output.push_str(plan.prefix);
        output.push_str(STYLE_OPEN);
    }
    let css_bytes = rewrite::materialize_css_budgeted(
        css.as_ref(),
        scope.as_deref(),
        &mut output,
        fixed_svg_bytes,
        max_svg_bytes,
        execution,
    )?;
    let total_svg_bytes = fixed_svg_bytes
        .checked_add(css_bytes)
        .ok_or_else(|| execution.svg_byte_count_overflow())?;
    execution.preflight_svg_byte_count(total_svg_bytes)?;
    let tail_bytes = total_svg_bytes.saturating_sub(output.len());
    output.try_reserve(tail_bytes).map_err(|error| {
        Error::svg_postprocess(
            "scoped-css",
            format!("failed to allocate scoped SVG: {error}"),
        )
    })?;
    if plan.location != InjectionLocation::Merge {
        output.push_str("</");
        output.push_str(plan.prefix);
        output.push_str(STYLE_CLOSE);
    }
    if plan.location == InjectionLocation::ExpandRoot {
        output.push_str("</");
        output.push_str(plan.prefix);
        output.push_str("svg>");
    }
    output.push_str(&base[plan.insertion..]);
    execution.checkpoint()?;
    if output.len() != total_svg_bytes {
        return Err(Error::svg_postprocess(
            "scoped-css",
            "scoped SVG byte projection changed during materialization",
        ));
    }
    validate_well_formed_svg_with_controls(&output, &mut checkpoint, &mut |elements, _| {
        work_meter.preflight_svg_element_count(elements, OperationPhase::Postprocess)?;
        Ok(())
    })?;
    Ok(Cow::Owned(output))
}

fn css_scope(
    svg_id: Option<&str>,
    root: SvgTag<'_>,
    execution: PostprocessWork<'_>,
) -> Result<Option<String>> {
    let Some(svg_id) = svg_id else {
        return Ok(None);
    };
    let mut checkpoint = || execution.checkpoint();
    let svg_id = trim_with_checkpoints(svg_id, &mut checkpoint)?;
    if svg_id.is_empty() {
        return Ok(None);
    }

    // Metadata recovered from raw SVG can contain the serialized attribute spelling.
    let decoded = if svg_id.contains(['&', '\t', '\r', '\n'])
        && extract_quoted_attr_with_checkpoints(root.raw(), "id", &mut checkpoint)? == Some(svg_id)
    {
        XmlCssSource::new(svg_id, CssXmlLocation::Attribute, &mut checkpoint)?
    } else {
        None
    };
    let svg_id = decoded.as_ref().map_or(svg_id, XmlCssSource::logical);
    for (iteration, _) in svg_id.chars().enumerate() {
        checkpoint_loop(iteration, &mut checkpoint)?;
    }
    let escaped = escape_css_identifier(svg_id);
    checkpoint()?;
    let escaped_bytes = escaped
        .len()
        .checked_add(1)
        .ok_or_else(|| execution.svg_byte_count_overflow())?;
    let mut scope = String::new();
    scope.try_reserve_exact(escaped_bytes).map_err(|error| {
        Error::svg_postprocess(
            "scoped-css",
            format!("failed to allocate scoped CSS root selector: {error}"),
        )
    })?;
    scope.push('#');
    scope.push_str(&escaped);
    checkpoint()?;
    Ok(Some(scope))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InjectionLocation {
    Merge,
    Wrap,
    ExpandRoot,
}

struct InjectionPlan<'a> {
    root: SvgTag<'a>,
    prefix: &'a str,
    insertion: usize,
    separator: &'static str,
    location: InjectionLocation,
}

impl<'a> InjectionPlan<'a> {
    fn locate(
        svg: &'a str,
        merge_into_existing_style: bool,
        execution: PostprocessWork<'_>,
    ) -> Result<Self> {
        let mut checkpoint = || execution.checkpoint();
        let mut scanner = SvgTagScanner::new(svg);
        let (root, prefix) = loop {
            let Some(tag) = scanner.next_with_checkpoints(&mut checkpoint)? else {
                return Err(Error::svg_postprocess("scoped-css", "missing SVG root"));
            };
            if let Some(name) = start_tag_name(tag.raw()) {
                if name.rsplit(':').next() != Some("svg") {
                    return Err(Error::svg_postprocess("scoped-css", "expected an SVG root"));
                }
                break (tag, &name[..name.len() - "svg".len()]);
            }
        };
        let mut plan = Self {
            root,
            prefix,
            insertion: root.end(),
            separator: "",
            location: InjectionLocation::Wrap,
        };
        if root.is_self_closing() {
            plan.location = InjectionLocation::ExpandRoot;
            return Ok(plan);
        }

        let namespaces = merge_into_existing_style
            .then(|| RootStyleNamespaces::read(root, prefix.is_empty(), &mut checkpoint))
            .transpose()?;
        let mut depth = 0usize;
        let mut subtree_has_style = false;
        while let Some(tag) = scanner.next_with_checkpoints(&mut checkpoint)? {
            if let Some(name) = start_tag_name(tag.raw()) {
                let (style_prefix, local_name) = name.rsplit_once(':').unwrap_or(("", name));
                let is_style = local_name == "style";
                if is_style
                    && depth == 0
                    && !tag.is_self_closing()
                    && let Some(namespaces) = &namespaces
                    && namespaces.contains_style(tag, style_prefix, &mut checkpoint)?
                {
                    let Some(close) =
                        scanner.matching_end_with_checkpoints(tag, &mut checkpoint)?
                    else {
                        return Err(Error::svg_postprocess("scoped-css", "unclosed SVG style"));
                    };
                    plan.insertion = close.start();
                    plan.location = InjectionLocation::Merge;
                    // The writer's bracket state starts at the inserted text. Close the raw
                    // text boundary if the preceding document bytes end with a bracket.
                    if svg[..plan.insertion].ends_with(']') {
                        plan.separator = "\n";
                    }
                    return Ok(plan);
                }
                subtree_has_style |= is_style;
                if !tag.is_self_closing() {
                    depth += 1;
                    continue;
                }
            } else if end_tag_name(tag.raw()).is_some() {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            } else {
                continue;
            }
            if depth == 0 && subtree_has_style {
                // Keep cascade order while making the inserted style a child of the SVG root.
                plan.insertion = tag.end();
                subtree_has_style = false;
            }
        }
        Ok(plan)
    }

    fn projected_svg_bytes(&self, svg_bytes: usize, css_bytes: usize) -> Option<usize> {
        let wrapper_bytes = if self.location == InjectionLocation::Merge {
            self.separator.len()
        } else {
            self.prefix
                .len()
                .checked_mul(2)?
                .checked_add(3 + STYLE_OPEN.len() + STYLE_CLOSE.len())?
        };
        let bytes = svg_bytes
            .checked_add(css_bytes)?
            .checked_add(wrapper_bytes)?;
        if self.location == InjectionLocation::ExpandRoot {
            // Replace the slash of `/>` with the complete closing `</prefix:svg>`.
            bytes.checked_add(self.prefix.len())?.checked_add(5)
        } else {
            Some(bytes)
        }
    }
}

struct RootStyleNamespaces<'a> {
    svg_prefixes: HashSet<&'a str>,
    legacy_unqualified: bool,
}

impl<'a> RootStyleNamespaces<'a> {
    fn read(
        root: SvgTag<'a>,
        unqualified_root: bool,
        checkpoint: &mut impl FnMut() -> Result<()>,
    ) -> Result<Self> {
        let raw = root.raw();
        let mut namespaces = Self {
            svg_prefixes: HashSet::new(),
            legacy_unqualified: unqualified_root,
        };
        let mut cursor = 0;
        while let Some(attribute) = next_svg_quoted_attr_with_checkpoints(raw, cursor, checkpoint)?
        {
            cursor = attribute.full_end;
            let name = &raw[attribute.name_start..attribute.name_end];
            let Some(prefix) = namespace_binding_prefix(name) else {
                continue;
            };
            let value = &raw[attribute.value_start..attribute.value_end];
            let binding = XmlCssSource::new(value, CssXmlLocation::Attribute, checkpoint)?;
            let namespace = binding.as_ref().map(XmlCssSource::logical);
            if namespace == Some(SVG_NAMESPACE) {
                namespaces.svg_prefixes.try_reserve(1).map_err(|error| {
                    Error::svg_postprocess(
                        "scoped-css",
                        format!("failed to store SVG namespace: {error}"),
                    )
                })?;
                namespaces.svg_prefixes.insert(prefix);
            }
            if prefix.is_empty() {
                namespaces.legacy_unqualified &= namespace == Some("");
            }
        }
        Ok(namespaces)
    }

    fn contains_style(
        &self,
        style: SvgTag<'_>,
        prefix: &str,
        checkpoint: &mut impl FnMut() -> Result<()>,
    ) -> Result<bool> {
        let legacy_style = prefix.is_empty() && self.legacy_unqualified;
        let raw = style.raw();
        let mut cursor = 0;
        while let Some(attribute) = next_svg_quoted_attr_with_checkpoints(raw, cursor, checkpoint)?
        {
            cursor = attribute.full_end;
            let name = &raw[attribute.name_start..attribute.name_end];
            if namespace_binding_prefix(name) == Some(prefix) {
                let value = &raw[attribute.value_start..attribute.value_end];
                let binding = XmlCssSource::new(value, CssXmlLocation::Attribute, checkpoint)?;
                let namespace = binding.as_ref().map(XmlCssSource::logical);
                return Ok(
                    namespace == Some(SVG_NAMESPACE) || (legacy_style && namespace == Some(""))
                );
            }
        }
        Ok(legacy_style || self.svg_prefixes.contains(prefix))
    }
}

fn namespace_binding_prefix(name: &str) -> Option<&str> {
    if name == "xmlns" {
        Some("")
    } else {
        name.strip_prefix("xmlns:")
            .filter(|prefix| !prefix.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{RenderResourcePolicy, ResourceLimitId, ResourceLimitPhase};
    use merman_model::{CancelReason, OperationControl};

    fn scoped_selector(selector: &str) -> String {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let execution = PostprocessWork(&work);
        let mut output = String::new();
        rewrite::materialize_css(
            &format!("{selector}{{color:red;}}"),
            Some("#diagram"),
            &mut output,
            execution,
        )
        .expect("valid scoped selector");
        output
            .split_once(" {")
            .map(|(selector, _)| selector.to_string())
            .expect("materialized selector and declaration block")
    }

    #[test]
    fn scoped_css_serializes_xml_text_once_at_the_exact_byte_limit() {
        let svg = r#"<s:svg xmlns:s="http://www.w3.org/2000/svg" id="7&amp;notes"><s:g/></s:svg>"#;
        let css = r#":root, .node[title="A&B"], :not(&) { content: "A < B ]]> C"; }"#;
        let expected = concat!(
            r#"<s:svg xmlns:s="http://www.w3.org/2000/svg" id="7&amp;notes">"#,
            r##"<s:style data-merman-postprocess="scoped-css">#\37 \26 notes, #\37 \26 notes "##,
            r##".node[title="A&amp;B"], #\37 \26 notes :not(#\37 \26 notes)"##,
            r#" { content: "A &lt; B ]]&gt; C"; }</s:style><s:g/></s:svg>"#,
        );
        let apply = |max| {
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgBytes, max)
                .unwrap();
            let work = OperationWorkMeter::new(policy);
            let result = apply_scoped_css(
                Cow::Borrowed(svg),
                css,
                Some("7&amp;notes"),
                CssOverridePolicy::Preserve,
                false,
                &work,
            );
            assert_eq!(work.used(), 0);
            assert_eq!(work.projected_svg_bytes(), 0);
            result
        };
        assert_eq!(apply(expected.len()).unwrap(), expected);
        let Error::ResourceLimitExceeded(details) = apply(expected.len() - 1).unwrap_err() else {
            panic!("expected a structured SVG byte limit error");
        };
        assert_eq!(details.phase, ResourceLimitPhase::SvgPostprocess);
        assert_eq!(details.limit, "max_svg_bytes");
        assert_eq!(details.actual, expected.len());
        assert_eq!(details.max, expected.len() - 1);
    }

    #[test]
    fn scoped_css_merges_only_the_first_direct_style_in_the_svg_namespace() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let head = concat!(
            r#"<s:svg xmlns:s="http://www.w3.org/2000/svg" xmlns:t="http://www.w3.org/2000/svg" id="diagram">"#,
            "<s:g><t:style>.nested{fill:blue;}</t:style></s:g>",
            r#"<t:style xmlns:t="urn:notes">.notes{fill:gray;}</t:style>"#,
            "<style>.unqualified{fill:black;}</style>",
        );
        let tail = "<s:style>.later{fill:orange;}</s:style></s:svg>";
        for (open, close) in [
            ("<t:style>", "</t:style>"),
            (
                r#"<u:style xmlns:u="http://www.w3.org/2000/svg">"#,
                "</u:style>",
            ),
            (
                r#"<style xmlns="http://www.w3.org/2000/sv&#103;">"#,
                "</style>",
            ),
        ] {
            let svg = format!("{head}{open}.base{{fill:red;}}{close}{tail}");
            let output = apply_scoped_css(
                Cow::Borrowed(&svg),
                ".node { fill: green; }",
                Some("diagram"),
                CssOverridePolicy::Preserve,
                true,
                &work,
            )
            .unwrap();
            assert_eq!(
                output,
                format!(
                    "{head}{open}.base{{fill:red;}}#diagram .node {{ fill: green; }}{close}{tail}"
                ),
            );
        }
    }

    #[test]
    fn scoped_css_wraps_after_a_nested_style_as_a_direct_root_child() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let head = concat!(
            r#"<s:svg xmlns:s="http://www.w3.org/2000/svg" id="diagram">"#,
            "<s:g><s:style>.node{fill:blue;}</s:style></s:g>",
        );
        let tail = "<s:g/></s:svg>";
        let svg = format!("{head}{tail}");
        let output = apply_scoped_css(
            Cow::Borrowed(&svg),
            ".node { fill: green; }",
            Some("diagram"),
            CssOverridePolicy::Preserve,
            true,
            &work,
        )
        .unwrap();
        assert_eq!(
            output,
            format!(
                r#"{head}<s:style data-merman-postprocess="scoped-css">#diagram .node {{ fill: green; }}</s:style>{tail}"#,
            ),
        );
    }

    #[test]
    fn scoped_css_locates_the_actual_root_and_style_close() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let prolog = "<!-- <svg><style></style></svg> -->";
        let root = "<svg id='diagram' data-note='a > b'>";
        let css = ".node { fill: red; }";
        let rule = "#diagram .node { fill: red; }";
        let apply = |svg, merge| {
            apply_scoped_css(
                Cow::Borrowed(svg),
                css,
                Some("diagram"),
                CssOverridePolicy::Preserve,
                merge,
                &work,
            )
            .unwrap()
            .into_owned()
        };
        let source = format!("{prolog}{root}<g/></svg>");
        assert_eq!(
            apply(&source, false),
            format!(
                r#"{prolog}{root}<style data-merman-postprocess="scoped-css">{rule}</style><g/></svg>"#
            ),
        );

        let style = "<style>/* base */<!-- </style> -->.base{fill:blue;}";
        let tail = "</style ><g><style>.nested{fill:green;}</style></g>";
        let source = format!("{prolog}{root}{style}{tail}</svg>");
        assert_eq!(
            apply(&source, true),
            format!("{prolog}{root}{style}{rule}{tail}</svg>"),
        );
        assert_eq!(
            apply(&source, false),
            format!(
                r#"{prolog}{root}{style}{tail}<style data-merman-postprocess="scoped-css">{rule}</style></svg>"#
            ),
        );
    }

    #[test]
    fn scoped_css_expands_an_empty_root_and_serializes_its_id() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let svg = r#"<s:svg xmlns:s="http://www.w3.org/2000/svg" id="7&amp;notes"/>"#;
        let output = apply_scoped_css(
            Cow::Borrowed(svg),
            ":root { fill: blue; }",
            Some("7&amp;notes"),
            CssOverridePolicy::Preserve,
            false,
            &work,
        )
        .unwrap();
        assert_eq!(
            output,
            concat!(
                r#"<s:svg xmlns:s="http://www.w3.org/2000/svg" id="7&amp;notes">"#,
                r##"<s:style data-merman-postprocess="scoped-css">#\37 \26 notes { fill: blue; }</s:style></s:svg>"##,
            ),
        );
    }

    #[test]
    fn scoped_css_removes_import_rules_without_an_id() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let css = concat!(
            r#"/* keep @import in the comment */@import;@\69mport;"#,
            r#"@font-face { font-family: Test; } .node{content:"@import";} "#,
        );
        let output = apply_scoped_css(
            Cow::Borrowed("<svg><g/></svg>"),
            css,
            None,
            CssOverridePolicy::Preserve,
            false,
            &work,
        )
        .unwrap();
        assert_eq!(
            output,
            concat!(
                r#"<svg><style data-merman-postprocess="scoped-css">/* keep @import in the comment */"#,
                r#"@font-face { font-family: Test; } .node{content:"@import";} </style><g/></svg>"#,
            ),
        );
    }

    #[test]
    fn scoped_css_keeps_a_raw_text_boundary_at_a_merge() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let output = apply_scoped_css(
            Cow::Borrowed("<svg><style>/* text */]]</style></svg>"),
            "> .note { fill: blue; }",
            None,
            CssOverridePolicy::Preserve,
            true,
            &work,
        )
        .unwrap();
        assert_eq!(
            output,
            "<svg><style>/* text */]]\n> .note { fill: blue; }</style></svg>"
        );
    }

    #[test]
    fn scoped_css_checks_terminal_xml_before_returning_an_edit() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let error = apply_scoped_css(
            Cow::Borrowed("<svg><g></svg>"),
            ".node { fill: red; }",
            None,
            CssOverridePolicy::Preserve,
            false,
            &work,
        )
        .unwrap_err();
        assert!(
            matches!(error, Error::SvgPostprocess { pass, .. } if pass == crate::svg_xml::XML_VALIDATION_PASS)
        );
    }

    #[test]
    fn scoped_css_replays_xml_writer_cancellation() {
        let control = OperationControl::new();
        let work = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control.clone(),
        );
        let css = format!(r#".node{{content:"{}";}}"#, "note ".repeat(1_024));
        // The first checkpoint is in the token walk. A single long text write then crosses
        // the XML sink's observation interval before the final parser checkpoint.
        control.cancel_after_checkpoints(1);
        let mut output = String::new();
        let error =
            rewrite::materialize_css(&css, None, &mut output, PostprocessWork(&work)).unwrap_err();
        let Error::Cancelled(cancelled) = error else {
            panic!("expected structured cancellation, got {error}");
        };
        assert_eq!(cancelled.phase, OperationPhase::Postprocess);
        assert_eq!(cancelled.reason, CancelReason::Requested);
        assert!(output.is_empty());
    }

    #[test]
    fn scoped_css_matches_mermaid_namespace_boundary_rules() {
        let cases = [
            ("& ~ *", "color: red;", "#diagram #diagram ~ *"),
            (
                "& \n\t \r \u{000C} \r\n + *",
                "color: red;",
                "#diagram #diagram \n\t \r  \r\n + *",
            ),
            ("&", "color: red;", "#diagram #diagram"),
            (
                "&",
                "font-family: serif; font-size: 12px; fill: red;",
                "#diagram",
            ),
            ("#diagram", "color: red;", "#diagram #diagram"),
            (
                "#diagram",
                "font-family: serif; font-size: 12px; fill: red;",
                "#diagram",
            ),
            ("& > *", "color: red;", "#diagram > *"),
            ("& *", "color: red;", "#diagram *"),
        ];

        for (selector, body, expected) in cases {
            let css = format!("{selector}{{{body}}}");
            let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
            let mut out = String::new();
            rewrite::materialize_css(&css, Some("#diagram"), &mut out, PostprocessWork(&work))
                .expect("CSS namespace rewriting admits all CSS whitespace");
            assert_eq!(
                out,
                format!("{expected} {{{body}}}"),
                "selector: {selector:?}"
            );
        }
    }

    #[test]
    fn scoped_css_preserves_root_svg_selector_qualifiers() {
        assert_eq!(
            scoped_selector(
                r#"svg[aria-roledescription="classDiagram"] g.classGroup rect, svg > g, :root, svg-icon"#,
            ),
            r#"#diagram[aria-roledescription="classDiagram"] g.classGroup rect, #diagram svg > g, #diagram, #diagram svg-icon"#
        );
    }

    #[test]
    fn scoped_css_does_not_escape_through_root_siblings_or_id_prefixes() {
        assert_eq!(
            scoped_selector(
                "svg + .outside, svg ~ .outside, svg:has(+ .outside), #diagram-other .node",
            ),
            "#diagram svg + .outside, #diagram svg ~ .outside, #diagram svg:has(+ .outside), #diagram #diagram-other .node"
        );
    }

    #[test]
    fn scoped_css_keeps_sibling_selectors_with_a_descendant_left_operand() {
        assert_eq!(
            scoped_selector(concat!(
                r".a + .b, #diagram > g ~ g, #diagr\61 m.notice /* note */ .a + .b, ",
                "& /* note */ + .b, #diagram.notice ~ .b, .note:has(+ .label)",
            )),
            concat!(
                r"#diagram .a + .b, #diagram > g ~ g, #diagr\61 m.notice /* note */ .a + .b, ",
                "#diagram #diagram /* note */ + .b, #diagram #diagram.notice ~ .b, ",
                "#diagram .note:has(+ .label)",
            )
        );
    }

    #[test]
    fn scoped_css_keeps_whitespace_that_belongs_to_selector_tokens() {
        assert_eq!(
            scoped_selector(r".note\ , & > .label, .section\31  "),
            r"#diagram .note\ , #diagram > .label, #diagram .section\31 "
        );
    }

    #[test]
    fn scoped_css_rejects_unsupported_and_recovered_rules() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        for scope in [Some("#diagram"), None] {
            for css in [
                "@scope (.note){.label{fill:red}}",
                r"@media all{@sco\70 e (.note){.label{fill:red}}}",
                "@notes local;",
                "@layer notes",
                ".a { fill:red; .b { fill:blue; } }",
                ".a { fill:red; /* note */ @media all {} }",
                ".a { --sample: { blue }; }",
                ".a { content: 'note",
                ".a { fill: rgb(1, 2, 3)",
                ".a { fill:red; } /* note",
            ] {
                let error = rewrite::projected_css_bytes(css, scope, PostprocessWork(&work))
                    .expect_err(css);
                assert!(
                    error.to_string().contains("invalid scoped CSS"),
                    "{css}: {error}"
                );
            }
        }
    }

    #[test]
    fn scoped_css_rejects_invalid_selector_delimiters() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        for selector in [
            "+ .note",
            "/* note */ ~ .label",
            "& || .label",
            "#diagram .note || .label",
            ".note > + .label",
            ".note +",
            ".note, /* note */",
            ".note; .label",
            ".note[data-label=']'] ]",
            ".note:is(.label] )",
            "&note",
            r".note:is(&\6c abel)",
        ] {
            let css = format!("{selector}{{fill:red}}");
            assert!(
                rewrite::projected_css_bytes(&css, Some("#diagram"), PostprocessWork(&work))
                    .is_err(),
                "{selector}"
            );
        }
    }

    #[test]
    fn scoped_css_preserves_keyframes_and_declaration_values() {
        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let keyframes = "@keyframes fade { from { opacity: 1; } to { opacity: 0; } }";
        let body = r#"--note:@sample;content:"{ } /* text */";fill:rgb(1,2,3)"#;
        let css = format!("@layer theme; {keyframes} @media all{{.note{{{body}}}}}");
        let mut output = String::new();
        rewrite::materialize_css(&css, Some("#diagram"), &mut output, PostprocessWork(&work))
            .unwrap();
        assert_eq!(
            output,
            format!("@layer theme;{keyframes}@media all{{#diagram .note {{{body}}}}}")
        );
    }

    #[test]
    fn scoped_css_parses_repeated_and_escaped_root_attributes() {
        assert_eq!(
            scoped_selector(r#"svg[data-label="a]b"][data-path="a\"b"] .node"#),
            r#"#diagram[data-label="a]b"][data-path="a\"b"] .node"#
        );
    }

    #[test]
    fn scoped_css_keeps_ambiguous_root_suffixes_inside_the_scope() {
        assert_eq!(
            scoped_selector(
                "svg[data-x] + .outside, svg[data-x]~.outside, svg[data-x] /* guard */ + .outside",
            ),
            "#diagram svg[data-x] + .outside, #diagram svg[data-x]~.outside, #diagram svg[data-x] /* guard */ + .outside"
        );
    }

    #[test]
    fn scoped_css_fails_closed_for_attribute_comments_and_sibling_suffixes() {
        assert_eq!(
            scoped_selector(
                "svg[data-x/* ] */] + .outside, svg[data-x]/*guard*/+.outside, svg[a][b] + .outside, svg[a][b] ~ .outside",
            ),
            "#diagram svg[data-x/* ] */] + .outside, #diagram svg[data-x]/*guard*/+.outside, #diagram svg[a][b] + .outside, #diagram svg[a][b] ~ .outside"
        );
    }

    #[test]
    fn scoped_css_handles_escaped_brackets_and_rejects_unclosed_attributes() {
        assert_eq!(
            scoped_selector(r"svg[data-label=a\]b] .node"),
            r"#diagram[data-label=a\]b] .node"
        );

        let work = OperationWorkMeter::new(RenderResourcePolicy::interactive());
        let execution = PostprocessWork(&work);
        let mut output = String::new();
        let error = rewrite::materialize_css(
            "svg[a][b{color:red;}",
            Some("#diagram"),
            &mut output,
            execution,
        )
        .expect_err("unclosed root attributes must fail before CSS injection");
        assert!(error.to_string().contains("invalid scoped CSS"));
        assert!(output.is_empty());
    }

    #[test]
    fn scoped_css_token_walk_observes_mid_stream_cancellation() {
        let control = OperationControl::new();
        let work = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control.clone(),
        );
        let css = ".node { fill: red; }".repeat(512);
        control.cancel_after_checkpoints(2);

        let error = rewrite::projected_css_bytes(&css, Some("#diagram"), PostprocessWork(&work))
            .expect_err("the CSS token walk must observe cancellation before completion");
        let Error::Cancelled(cancelled) = error else {
            panic!("expected structured cancellation, got {error}");
        };
        assert_eq!(cancelled.phase, OperationPhase::Postprocess);
        assert_eq!(cancelled.reason, CancelReason::Requested);
    }
}
