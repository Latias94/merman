mod admission;

use super::{IconDefsPlacement, IconIdScope, IconRegistry, ParsedIconBody, ResolvedIcon};
use crate::number_format::canonical_number;
use merman_markup::sanitize::{SanitizeFailure, SanitizeOutputSink};
use merman_model::OperationPhase;
#[cfg(test)]
use quick_xml::events::Event;
use std::cell::Cell;

const MERMAID_UNKNOWN_ICON_BODY: &str = r#"<g><rect width="80" height="80" style="fill: #087ebf; stroke-width: 0px;"/><text transform="translate(21.16 64.67)" style="fill: #fff; font-family: ArialMT, Arial; font-size: 67.75px;"><tspan x="0" y="0">?</tspan></text></g>"#;

/// Emits the Mermaid placeholder for an unresolved icon.
pub fn mermaid_unknown_icon_svg(width: f64, height: f64) -> String {
    let width = canonical_number(width);
    let height = canonical_number(height);
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 80 80">{MERMAID_UNKNOWN_ICON_BODY}</svg>"#
    )
}

/// Emits one admitted, sanitized, and ID-scoped icon using the operation budget.
pub fn render_icon(
    registry: &IconRegistry,
    request: IconRenderRequest<'_>,
) -> crate::Result<Option<String>> {
    registry
        .resolve_icon(request.icon_name, request.fallback_prefix)
        .map(|icon| render_resolved_icon(icon, icon.parsed_body(), &request))
        .transpose()
}

/// Borrowed inputs for an SVG icon occurrence.
pub struct IconRenderRequest<'a> {
    pub icon_name: &'a str,
    pub width_px: f64,
    pub height_px: f64,
    pub fallback_prefix: Option<&'a str>,
    pub id_scope: IconIdScope,
    pub effective_config: &'a merman_model::presentation::PresentationConfig,
    pub work_meter: &'a crate::resources::OperationWorkMeter,
}

const WORK_BYTES_PER_UNIT: usize = 256;
// XML attribute escaping expands one source scalar by at most `&quot;` (six bytes).
// This also covers spelling out the closing names of admitted self-closing SVG elements.
// Per-element additions cover the longest supported default namespace declaration, an XLink
// binding, and Mermaid's target hook. The outer SVG and optional transform add two elements.
const SANITIZER_MAX_BYTE_EXPANSION: usize = "&quot;".len();
const SANITIZER_MAX_ADDED_BYTES_PER_ELEMENT: usize =
    r#" xmlns="http://www.w3.org/1998/Math/MathML""#.len()
        + r#" xmlns:xlink="http://www.w3.org/1999/xlink""#.len()
        + r#" rel="noopener""#.len();

#[derive(Debug, Clone, PartialEq, Eq)]
enum BoundedSanitizeError {
    OutputLimitExceeded { max_bytes: usize },
    ParseInputLimitExceeded { max_bytes: usize },
    AllocationFailed,
    Control(crate::resources::OperationWorkError),
}

#[derive(Debug)]
struct BoundedSanitizeSink<'a> {
    max_output_bytes: usize,
    max_parse_input_bytes: usize,
    parse_work: Cell<usize>,
    work_meter: &'a crate::resources::OperationWorkMeter,
}

impl<'a> BoundedSanitizeSink<'a> {
    const fn new(
        max_output_bytes: usize,
        max_parse_input_bytes: usize,
        work_meter: &'a crate::resources::OperationWorkMeter,
    ) -> Self {
        Self {
            max_output_bytes,
            max_parse_input_bytes,
            parse_work: Cell::new(0),
            work_meter,
        }
    }

    const fn output_limit_error(&self) -> BoundedSanitizeError {
        BoundedSanitizeError::OutputLimitExceeded {
            max_bytes: self.max_output_bytes,
        }
    }
}

impl SanitizeOutputSink for BoundedSanitizeSink<'_> {
    type Error = BoundedSanitizeError;

    fn checkpoint(&self) -> Result<(), Self::Error> {
        self.work_meter
            .checkpoint(OperationPhase::Emit)
            .map_err(BoundedSanitizeError::Control)
    }

    fn charge_parse_work(&self, additional: usize) -> Result<(), Self::Error> {
        self.work_meter
            .charge_emit_work(additional)
            .map_err(BoundedSanitizeError::Control)
    }

    fn check_parse_storage(
        &self,
        input_bytes: usize,
        nodes: usize,
        retained_bytes: usize,
    ) -> Result<(), Self::Error> {
        self.checkpoint()?;
        if input_bytes > self.max_parse_input_bytes {
            return Err(BoundedSanitizeError::ParseInputLimitExceeded {
                max_bytes: self.max_parse_input_bytes,
            });
        }
        if nodes == 0 && retained_bytes == 0 {
            self.parse_work.set(0);
        }
        // Charge tokenizer input, tree construction/policy visits, and retained markup before
        // each parser allocation. A second Mermaid sanitization stage starts a new accounting
        // epoch; it still contributes to the same operation ledger.
        let work = nodes
            .checked_mul(2)
            .and_then(|work| work.checked_add(ceil_div(input_bytes, WORK_BYTES_PER_UNIT)))
            .and_then(|work| work.checked_add(ceil_div(retained_bytes, WORK_BYTES_PER_UNIT)))
            .ok_or_else(|| BoundedSanitizeError::Control(self.work_meter.arithmetic_overflow()))?;
        let additional = work.saturating_sub(self.parse_work.get());
        self.work_meter
            .charge_emit_work(additional)
            .map_err(BoundedSanitizeError::Control)?;
        self.parse_work.set(work);
        Ok(())
    }

    fn checked_output_len(&self, current: usize, additional: usize) -> Result<usize, Self::Error> {
        let next = current
            .checked_add(additional)
            .ok_or_else(|| self.output_limit_error())?;
        if next > self.max_output_bytes {
            return Err(self.output_limit_error());
        }
        Ok(next)
    }

    fn string_with_capacity(&self, capacity: usize) -> Result<String, Self::Error> {
        self.checked_output_len(0, capacity)?;
        let mut output = String::new();
        output
            .try_reserve_exact(capacity)
            .map_err(|_| BoundedSanitizeError::AllocationFailed)?;
        Ok(output)
    }

    fn output_buffer(&self, input_len: usize) -> Result<Vec<u8>, Self::Error> {
        let mut output = Vec::new();
        output
            .try_reserve_exact(input_len.min(self.max_output_bytes))
            .map_err(|_| BoundedSanitizeError::AllocationFailed)?;
        Ok(output)
    }

    fn push_output_chunk(&self, output: &mut Vec<u8>, chunk: &[u8]) -> Result<(), Self::Error> {
        self.checked_output_len(output.len(), chunk.len())?;
        output
            .try_reserve(chunk.len())
            .map_err(|_| BoundedSanitizeError::AllocationFailed)?;
        output.extend_from_slice(chunk);
        Ok(())
    }
}

fn render_resolved_icon(
    icon: &ResolvedIcon,
    body: &ParsedIconBody,
    request: &IconRenderRequest<'_>,
) -> crate::Result<String> {
    let width = render_dimension(request.width_px, "width")?;
    let height = render_dimension(request.height_px, "height")?;
    let transformed = transformed_icon(icon)?;
    let xlink_attr = if body.uses_xlink() {
        r#" xmlns:xlink="http://www.w3.org/1999/xlink""#
    } else {
        ""
    };
    let open = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg"{xlink_attr} width="{width}" height="{height}" viewBox="{} {} {} {}">"#,
        js_number(transformed.left),
        js_number(transformed.top),
        js_number(transformed.width),
        js_number(transformed.height),
    );
    let (wrapper_start, wrapper_end, defs) = match transformed.wrapper.as_deref() {
        Some(start) => (start, "</g>", IconDefsPlacement::Hoisted),
        None => ("", "", IconDefsPlacement::Inline),
    };
    let projected_body_bytes = body
        .rewritten_len(defs)
        .ok()
        .and_then(|bytes| bytes.checked_add(wrapper_start.len()))
        .and_then(|bytes| bytes.checked_add(wrapper_end.len()))
        .ok_or_else(|| crate::Error::icon_processing("transformed icon size overflowed"))?;
    let projected_svg_bytes = open
        .len()
        .checked_add(projected_body_bytes)
        .and_then(|bytes| bytes.checked_add("</svg>".len()))
        .ok_or_else(|| crate::Error::icon_processing("projected icon SVG size overflowed"))?;
    let sanitizer_ceiling = sanitizer_output_ceiling(projected_svg_bytes, body.element_count())?;
    let work_units = icon_render_work_units(body, projected_svg_bytes, sanitizer_ceiling)?;

    // Both ledgers are charged before cloning the retained body or allocating the assembled SVG.
    request.work_meter.charge_emit_work(work_units)?;
    request.work_meter.charge_svg_bytes(projected_svg_bytes)?;

    let rewritten = body.rewrite_ids(request.id_scope, defs).map_err(|_| {
        crate::Error::icon_processing(match defs {
            IconDefsPlacement::Inline => "validated icon ID scoping failed",
            IconDefsPlacement::Hoisted => "validated icon transform assembly failed",
        })
    })?;
    let (definitions, content) = rewritten.untrusted_xml_parts();
    let mut raw_svg = String::with_capacity(projected_svg_bytes);
    raw_svg.push_str(&open);
    raw_svg.push_str(definitions);
    raw_svg.push_str(wrapper_start);
    raw_svg.push_str(content);
    raw_svg.push_str(wrapper_end);
    raw_svg.push_str("</svg>");
    if raw_svg.len() > projected_svg_bytes {
        return Err(crate::Error::icon_processing(
            "assembled icon SVG exceeded its precharged size",
        ));
    }

    // Mermaid performs sanitization after transforms, deterministic ID replacement, and outer SVG
    // assembly. The effective request config must therefore be applied on every render.
    let requested_growth = sanitizer_ceiling - projected_svg_bytes;
    let growth_reservation = request
        .work_meter
        .reserve_svg_bytes_up_to(requested_growth)?;
    let reserved_svg_bytes = projected_svg_bytes
        .checked_add(growth_reservation.additional_bytes)
        .ok_or_else(|| crate::Error::icon_processing("sanitizer reservation overflowed"))?;
    let sanitize_sink =
        BoundedSanitizeSink::new(reserved_svg_bytes, sanitizer_ceiling, request.work_meter);
    let sanitized = match merman_markup::sanitize::sanitize_xhtml_with_sink(
        &raw_svg,
        request.effective_config.as_config(),
        &sanitize_sink,
    ) {
        Ok(sanitized) => sanitized,
        Err(SanitizeFailure::Output(BoundedSanitizeError::Control(error))) => {
            return Err(error.into());
        }
        Err(SanitizeFailure::Output(BoundedSanitizeError::OutputLimitExceeded { .. })) => {
            request
                .work_meter
                .reconcile_svg_bytes(reserved_svg_bytes, 0)?;
            if let Some(error) = growth_reservation.limit_error {
                return Err(request
                    .work_meter
                    .terminate_absolute_resource_error(error, OperationPhase::Emit)
                    .into());
            }
            return Err(crate::Error::icon_processing(
                "icon SVG sanitizer exceeded its fixed expansion ceiling",
            ));
        }
        Err(SanitizeFailure::RejectedInput) => {
            request
                .work_meter
                .reconcile_svg_bytes(reserved_svg_bytes, 0)?;
            return Err(crate::Error::invalid_icon_output(
                "icon SVG sanitizer rejected the output",
            ));
        }
        Err(SanitizeFailure::Output(BoundedSanitizeError::ParseInputLimitExceeded { .. })) => {
            request
                .work_meter
                .reconcile_svg_bytes(reserved_svg_bytes, 0)?;
            return Err(crate::Error::icon_processing(
                "icon sanitizer input exceeded its admitted serialization ceiling",
            ));
        }
        Err(
            SanitizeFailure::Output(BoundedSanitizeError::AllocationFailed)
            | SanitizeFailure::InvalidUtf8Output,
        ) => {
            request
                .work_meter
                .reconcile_svg_bytes(reserved_svg_bytes, 0)?;
            return Err(crate::Error::icon_processing(
                "icon SVG sanitizer failed internally",
            ));
        }
        Err(_) => {
            request
                .work_meter
                .reconcile_svg_bytes(reserved_svg_bytes, 0)?;
            return Err(crate::Error::icon_processing(
                "icon SVG sanitizer returned an unknown failure",
            ));
        }
    };
    if sanitized.is_empty() {
        request
            .work_meter
            .reconcile_svg_bytes(reserved_svg_bytes, 0)?;
        return Err(crate::Error::invalid_icon_output(
            "sanitization removed the complete icon SVG",
        ));
    }
    let validation = admission::validate_icon_svg(
        &sanitized,
        body,
        request.id_scope,
        &mut || {
            request
                .work_meter
                .checkpoint(OperationPhase::Postprocess)
                .map_err(crate::Error::from)
        },
        &mut |elements, _tree_depth| {
            request
                .work_meter
                .preflight_svg_element_count(elements, OperationPhase::Postprocess)
                .map_err(crate::Error::from)
        },
    );
    if let Err(error) = validation {
        if matches!(
            &error,
            crate::Error::Cancelled(_)
                | crate::Error::ResourceLimitExceeded(_)
                | crate::Error::OperationResourceTerminal(_)
        ) {
            return Err(error);
        }
        request.work_meter.checkpoint(OperationPhase::Postprocess)?;
        request
            .work_meter
            .reconcile_svg_bytes(reserved_svg_bytes, 0)?;
        if matches!(
            error,
            crate::Error::InvalidIconOutput { .. } | crate::Error::IconProcessing { .. }
        ) {
            return Err(error);
        }
        return Err(crate::Error::icon_processing(
            "sanitizer produced invalid SVG XML",
        ));
    }
    request
        .work_meter
        .reconcile_svg_bytes(reserved_svg_bytes, sanitized.len())?;
    Ok(sanitized)
}

fn sanitizer_output_ceiling(
    projected_svg_bytes: usize,
    element_count: usize,
) -> crate::Result<usize> {
    projected_svg_bytes
        .checked_mul(SANITIZER_MAX_BYTE_EXPANSION)
        .and_then(|bytes| {
            element_count
                .checked_add(2)?
                .checked_mul(SANITIZER_MAX_ADDED_BYTES_PER_ELEMENT)
                .and_then(|overhead| bytes.checked_add(overhead))
        })
        .ok_or_else(|| crate::Error::icon_processing("sanitizer output limit overflowed"))
}

fn icon_render_work_units(
    body: &ParsedIconBody,
    projected_svg_bytes: usize,
    sanitizer_ceiling: usize,
) -> crate::Result<usize> {
    let edit_work = body
        .edit_count()
        .checked_mul(4)
        .ok_or_else(|| crate::Error::icon_processing("icon edit work estimate overflowed"))?;
    let projected_work = ceil_div(projected_svg_bytes, WORK_BYTES_PER_UNIT);
    let sanitizer_work = ceil_div(sanitizer_ceiling, WORK_BYTES_PER_UNIT);
    ceil_div(body.source_len(), WORK_BYTES_PER_UNIT)
        // Assembly is bounded by the transformed source. Tokenizer/tree work is charged by
        // check_parse_storage before allocation, independently of emitted output length.
        .checked_add(projected_work)
        // At most two Mermaid serialization stages plus final XML and icon resource admission.
        .and_then(|work| work.checked_add(sanitizer_work.checked_mul(3)?))
        .and_then(|work| work.checked_add(edit_work))
        .and_then(|work| work.checked_add(1))
        .ok_or_else(|| crate::Error::icon_processing("icon render work estimate overflowed"))
}

const fn ceil_div(value: usize, divisor: usize) -> usize {
    value / divisor + if value.is_multiple_of(divisor) { 0 } else { 1 }
}

fn render_dimension(value: f64, name: &'static str) -> crate::Result<String> {
    if !value.is_finite() || value <= 0.0 {
        return Err(crate::Error::invalid_icon_output(format!(
            "requested icon {name} is not finite and positive"
        )));
    }
    Ok(js_number(value))
}

struct TransformedIcon {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
    wrapper: Option<String>,
}

fn transformed_icon(icon: &ResolvedIcon) -> crate::Result<TransformedIcon> {
    let [mut left, mut top, mut width, mut height] = icon.view_box();
    let mut transformations = Vec::with_capacity(3);
    let mut rotation = i32::from(icon.rotate());

    if icon.h_flip() {
        if icon.v_flip() {
            rotation += 2;
        } else {
            transformations.push(format!(
                "translate({} {})",
                js_number(width + left),
                js_number(-top)
            ));
            transformations.push("scale(-1 1)".to_string());
            left = 0.0;
            top = 0.0;
        }
    } else if icon.v_flip() {
        transformations.push(format!(
            "translate({} {})",
            js_number(-left),
            js_number(height + top)
        ));
        transformations.push("scale(1 -1)".to_string());
        left = 0.0;
        top = 0.0;
    }

    rotation = rotation.rem_euclid(4);
    match rotation {
        1 => {
            let center = height / 2.0 + top;
            transformations.insert(
                0,
                format!("rotate(90 {} {})", js_number(center), js_number(center)),
            );
        }
        2 => transformations.insert(
            0,
            format!(
                "rotate(180 {} {})",
                js_number(width / 2.0 + left),
                js_number(height / 2.0 + top)
            ),
        ),
        3 => {
            let center = width / 2.0 + left;
            transformations.insert(
                0,
                format!("rotate(-90 {} {})", js_number(center), js_number(center)),
            );
        }
        _ => {}
    }
    if rotation % 2 == 1 {
        std::mem::swap(&mut left, &mut top);
        std::mem::swap(&mut width, &mut height);
    }

    for value in [left, top, width, height] {
        if !value.is_finite() {
            return Err(crate::Error::invalid_icon_output(
                "icon transformation produced non-finite geometry",
            ));
        }
    }
    let wrapper = (!transformations.is_empty())
        .then(|| format!(r#"<g transform="{}">"#, transformations.join(" ")));
    Ok(TransformedIcon {
        left,
        top,
        width,
        height,
        wrapper,
    })
}

fn js_number(mut value: f64) -> String {
    if value == -0.0 {
        value = 0.0;
    }
    let mut buffer = ryu_js::Buffer::new();
    buffer.format_finite(value).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icon_registry::{IconIdScopePrefix, IconPack, IconRegistryResourceLimitId};
    use crate::resources::{OperationWorkMeter, RenderResourcePolicy, ResourceLimitId};
    use merman_model::{
        MermaidConfig, OperationControl,
        presentation::PresentationConfig,
        resources::{InputResourcePolicy, ResourceProfile},
    };
    use serde_json::json;

    fn presentation_config(value: serde_json::Value) -> PresentationConfig {
        PresentationConfig::from_config_controlled(
            MermaidConfig::from_value(value),
            &InputResourcePolicy::for_profile(ResourceProfile::UnboundedForTrustedInput),
            &OperationControl::new(),
        )
        .unwrap()
        .unwrap()
    }

    fn icon_id_scope_for_test(value: &str) -> IconIdScope {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        IconIdScopePrefix::from_parts(&[value], &meter)
            .unwrap()
            .scope_parts(&[], &meter)
            .unwrap()
    }

    #[derive(Debug)]
    struct InvalidUtf8Sink<'a>(BoundedSanitizeSink<'a>);

    impl SanitizeOutputSink for InvalidUtf8Sink<'_> {
        type Error = BoundedSanitizeError;

        fn checked_output_len(
            &self,
            current: usize,
            additional: usize,
        ) -> Result<usize, Self::Error> {
            self.0.checked_output_len(current, additional)
        }

        fn string_with_capacity(&self, capacity: usize) -> Result<String, Self::Error> {
            self.0.string_with_capacity(capacity)
        }

        fn output_buffer(&self, input_len: usize) -> Result<Vec<u8>, Self::Error> {
            self.0.output_buffer(input_len)
        }

        fn push_output_chunk(&self, output: &mut Vec<u8>, chunk: &[u8]) -> Result<(), Self::Error> {
            self.0.push_output_chunk(output, chunk)?;
            if let Some(first) = output.first_mut() {
                *first = u8::MAX;
            }
            Ok(())
        }
    }

    fn registry_with_icon(body: &str) -> IconRegistry {
        let json = serde_json::to_vec(&json!({
            "prefix": "test",
            "icons": {"icon": {"body": body}}
        }))
        .unwrap();
        IconRegistry::from_packs([IconPack::new(&json)]).expect("test icon body must be admitted")
    }

    fn render(
        body: &str,
        security_level: &str,
        policy: RenderResourcePolicy,
    ) -> crate::Result<String> {
        render_with_work_usage(body, security_level, policy).0
    }

    fn render_with_work_usage(
        body: &str,
        security_level: &str,
        policy: RenderResourcePolicy,
    ) -> (crate::Result<String>, usize) {
        let registry = registry_with_icon(body);
        let config = presentation_config(json!({
            "securityLevel": security_level,
            "htmlLabels": true
        }));
        let work_meter = OperationWorkMeter::new(policy);
        let result = render_icon(
            &registry,
            IconRenderRequest {
                icon_name: "test:icon",
                width_px: 16.0,
                height_px: 16.0,
                fallback_prefix: None,
                id_scope: icon_id_scope_for_test("icon-scope"),
                effective_config: &config,
                work_meter: &work_meter,
            },
        );
        (
            result.map(|svg| svg.expect("test icon must resolve")),
            work_meter.used(),
        )
    }

    fn render_repeated_with_usage(
        body: &str,
        security_level: &str,
        repetitions: usize,
        policy: RenderResourcePolicy,
    ) -> (crate::Result<Vec<String>>, usize, usize) {
        let registry = registry_with_icon(body);
        let config = presentation_config(json!({
            "securityLevel": security_level,
            "htmlLabels": true
        }));
        let work_meter = OperationWorkMeter::new(policy);
        let mut rendered = Vec::with_capacity(repetitions);
        let result = (|| {
            for index in 0..repetitions {
                let scope = format!("icon-scope-{index}");
                rendered.push(
                    render_icon(
                        &registry,
                        IconRenderRequest {
                            icon_name: "test:icon",
                            width_px: 16.0,
                            height_px: 16.0,
                            fallback_prefix: None,
                            id_scope: icon_id_scope_for_test(&scope),
                            effective_config: &config,
                            work_meter: &work_meter,
                        },
                    )?
                    .expect("test icon must resolve"),
                );
            }
            Ok(rendered)
        })();
        (result, work_meter.used(), work_meter.projected_svg_bytes())
    }

    #[test]
    fn recoverable_icon_markup_is_sanitized_in_strict_and_loose_modes() {
        let body = "<select><xmp><script>alert(1)</script></xmp></select>";
        for security_level in ["strict", "loose"] {
            let rendered = render(
                body,
                security_level,
                RenderResourcePolicy::unbounded_for_trusted_input(),
            )
            .expect("HTML5 recovery retains a safe, well-formed SVG");
            assert!(!rendered.contains("<script"), "{rendered}");
            assert!(!rendered.contains("alert(1)"), "{rendered}");
            assert!(rendered.starts_with("<svg"), "{rendered}");
            assert!(rendered.ends_with("</svg>"), "{rendered}");
        }
    }

    #[test]
    fn bounded_sanitizer_accepts_exact_output_limit_and_rejects_one_less() {
        let input = r#"<a href="https://example.com" target="_blank">example</a>"#;
        let config = presentation_config(json!({
            "securityLevel": "strict",
            "htmlLabels": true
        }));
        let expected = merman_markup::sanitize::sanitize_xhtml(input, config.as_config());
        assert!(expected.contains(r#"target="_blank""#));
        assert!(expected.contains(r#"rel="noopener""#));
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());

        assert_eq!(
            merman_markup::sanitize::sanitize_xhtml_with_sink(
                input,
                config.as_config(),
                &BoundedSanitizeSink::new(expected.len(), 4096, &meter),
            )
            .unwrap(),
            expected
        );
        assert_eq!(
            merman_markup::sanitize::sanitize_xhtml_with_sink(
                input,
                config.as_config(),
                &BoundedSanitizeSink::new(expected.len() - 1, 4096, &meter),
            ),
            Err(SanitizeFailure::Output(
                BoundedSanitizeError::OutputLimitExceeded {
                    max_bytes: expected.len() - 1,
                },
            ))
        );
    }

    #[test]
    fn bounded_sanitizer_classifies_allocation_and_invalid_utf8_failures() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        assert_eq!(
            BoundedSanitizeSink::new(usize::MAX, 4096, &meter).string_with_capacity(usize::MAX),
            Err(BoundedSanitizeError::AllocationFailed)
        );

        let config = presentation_config(json!({
            "securityLevel": "strict",
            "htmlLabels": true
        }));
        assert_eq!(
            merman_markup::sanitize::sanitize_xhtml_with_sink(
                "<b>ok</b>",
                config.as_config(),
                &InvalidUtf8Sink(BoundedSanitizeSink::new(4096, 4096, &meter)),
            ),
            Err(SanitizeFailure::InvalidUtf8Output)
        );
    }

    #[test]
    fn bounded_sanitizer_admits_parser_input_independently_of_output() {
        let input = "<script>removed</script><b>ok</b>";
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let config = presentation_config(json!({
            "securityLevel": "strict",
            "htmlLabels": true
        }));
        assert_eq!(
            merman_markup::sanitize::sanitize_xhtml_with_sink(
                input,
                config.as_config(),
                &BoundedSanitizeSink::new(4096, input.len() - 1, &meter),
            ),
            Err(SanitizeFailure::Output(
                BoundedSanitizeError::ParseInputLimitExceeded {
                    max_bytes: input.len() - 1,
                },
            )),
        );
    }

    #[test]
    fn bounded_sanitizer_charges_tree_storage_and_replays_cancellation() {
        let input = "<b>ok</b>";
        let config = presentation_config(json!({
            "securityLevel": "strict",
            "htmlLabels": true
        }));
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        let meter = OperationWorkMeter::new(policy);
        let error = merman_markup::sanitize::sanitize_xhtml_with_sink(
            input,
            config.as_config(),
            &BoundedSanitizeSink::new(4096, 4096, &meter),
        )
        .expect_err("tree growth must be charged before it is retained");
        assert!(matches!(
            error,
            SanitizeFailure::Output(BoundedSanitizeError::Control(
                crate::resources::OperationWorkError::ResourceLimitExceeded(_),
            )),
        ));

        let control = merman_model::OperationControl::new();
        control.cancel_after_checkpoints(8);
        let meter = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control,
        );
        let error = merman_markup::sanitize::sanitize_xhtml_with_sink(
            input,
            config.as_config(),
            &BoundedSanitizeSink::new(4096, 4096, &meter),
        )
        .expect_err("cancellation is observed inside HTML5 parsing");
        let SanitizeFailure::Output(BoundedSanitizeError::Control(error)) = error else {
            panic!("sanitizer must retain its caller-owned terminal error");
        };
        assert!(matches!(
            error,
            crate::resources::OperationWorkError::Cancelled(_)
        ));
        assert_eq!(meter.checkpoint(OperationPhase::Postprocess), Err(error));
    }

    #[test]
    fn icon_xhtml_projection_preserves_svg_and_xlink_namespaces() {
        let body = r##"<defs><path id="p" d="M0 0h1v1z"/><filter><feImage xlink:href="#p"/></filter></defs><path d="M0 0h1v1z"/>"##;
        let rendered = render(
            body,
            "strict",
            RenderResourcePolicy::unbounded_for_trusted_input(),
        )
        .expect("safe XLink references remain well-formed SVG");
        let mut reader = quick_xml::NsReader::from_str(&rendered);
        reader.config_mut().enable_all_checks(true);
        let mut xlink_seen = false;
        loop {
            match reader.read_event().expect("sanitized SVG is XML") {
                Event::Start(element) | Event::Empty(element) => {
                    let (namespace, _) = reader.resolver().resolve_element(element.name());
                    assert!(
                        matches!(namespace, quick_xml::name::ResolveResult::Bound(ns)
                        if ns.as_ref() == "http://www.w3.org/2000/svg")
                    );
                    for attribute in element.attributes() {
                        let attribute = attribute.expect("namespace attributes are unique");
                        if attribute.key.as_ref() == "xlink:href" {
                            let (namespace, _) = reader.resolver().resolve_attribute(attribute.key);
                            assert!(
                                matches!(namespace, quick_xml::name::ResolveResult::Bound(ns)
                                if ns.as_ref() == "http://www.w3.org/1999/xlink")
                            );
                            assert!(attribute.value.starts_with("#IconifyId"), "{rendered}");
                            xlink_seen = true;
                        }
                    }
                }
                Event::Eof => break,
                _ => {}
            }
        }
        assert!(xlink_seen, "{rendered}");
    }

    #[test]
    fn active_external_icon_content_is_removed_or_rejected_in_strict_and_loose_modes() {
        let cases = [
            ("script", "<script>alert(1)</script><path d=\"M0 0h1v1z\"/>"),
            ("event", "<path onload=\"alert(1)\" d=\"M0 0h1v1z\"/>"),
            (
                "style",
                "<style>.owned{fill:red}</style><path class=\"owned\" d=\"M0 0h1v1z\"/>",
            ),
            (
                "foreign-object",
                "<foreignObject><div onclick=\"alert(1)\">owned</div></foreignObject><path d=\"M0 0h1v1z\"/>",
            ),
            (
                "href",
                "<a href=\"javascript:alert(1)\"><path d=\"M0 0h1v1z\"/></a>",
            ),
            (
                "xlink-href",
                "<a xmlns:xlink=\"http://www.w3.org/1999/xlink\" xlink:href=\"javascript:alert(1)\"><path d=\"M0 0h1v1z\"/></a>",
            ),
        ];

        for security_level in ["strict", "loose"] {
            for (name, body) in cases {
                let result = render(
                    body,
                    security_level,
                    RenderResourcePolicy::unbounded_for_trusted_input(),
                );
                if matches!(name, "href" | "xlink-href") {
                    assert!(matches!(
                        result,
                        Err(crate::Error::InvalidIconOutput { .. })
                    ));
                    continue;
                }
                let rendered = result.unwrap_or_else(|error| {
                    panic!("{name} must sanitize safely in {security_level} mode: {error}")
                });
                let lower = rendered.to_ascii_lowercase();
                for forbidden in [
                    "<script",
                    "onload=",
                    "onclick=",
                    "<style",
                    "<foreignobject",
                    "javascript:",
                    "xlink:href=",
                ] {
                    assert!(
                        !lower.contains(forbidden),
                        "{name} retained {forbidden:?} in {security_level} mode: {rendered}"
                    );
                }
                assert!(lower.starts_with("<svg"), "{rendered}");
                assert!(lower.ends_with("</svg>"), "{rendered}");
            }
        }
    }

    #[test]
    fn safe_sanitizer_growth_is_accounted_at_the_svg_limit() {
        let body = r#"<path d="M0 0h16v16H0z"/>"#;
        let rendered = render(
            body,
            "strict",
            RenderResourcePolicy::unbounded_for_trusted_input(),
        )
        .expect("safe sanitizer growth is accepted");
        assert!(rendered.contains(r#"<path d="M0 0h16v16H0z"></path>"#));

        let exact = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, rendered.len())
            .unwrap();
        assert_eq!(render(body, "strict", exact).unwrap(), rendered);

        let one_less = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, rendered.len() - 1)
            .unwrap();
        let error = render(body, "strict", one_less)
            .expect_err("sanitized output one byte above the SVG budget must be rejected");
        assert!(matches!(error, crate::Error::ResourceLimitExceeded(_)));
    }

    #[test]
    fn icon_xml_validation_preserves_resource_error_classification() {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgElements, 1)
            .unwrap();

        let error = render("<path d=\"M0 0h16v16H0z\"/>", "strict", policy)
            .expect_err("the generated svg and path exceed the one-element validation limit");

        assert!(matches!(error, crate::Error::ResourceLimitExceeded(_)));
    }

    #[test]
    fn icon_terminal_admission_keeps_scoped_paint_and_embedded_raster() {
        const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let body = format!(
            r##"<defs><linearGradient id="paint"><stop stop-color="red"/></linearGradient></defs><path style="fill:url('#paint');stroke:rgb(0 0 0)" d="M0 0h1v1z"/><image href="{PNG}" width="1" height="1"/>"##
        );
        let svg = render(
            &body,
            "strict",
            RenderResourcePolicy::unbounded_for_trusted_input(),
        )
        .expect("scoped paint and inline raster are preserved");
        let doc = roxmltree::Document::parse(&svg).unwrap();
        let paint = doc
            .descendants()
            .find(|node| node.has_tag_name("linearGradient"))
            .unwrap();
        let paint_id = paint.attribute("id").unwrap();
        assert!(paint_id.starts_with("IconifyId"));
        let path = doc
            .descendants()
            .find(|node| node.has_tag_name("path"))
            .unwrap();
        assert_eq!(
            path.attribute("style"),
            Some(format!("fill:url('#{paint_id}');stroke:rgb(0 0 0)").as_str())
        );
        let image = doc
            .descendants()
            .find(|node| node.has_tag_name("image"))
            .unwrap();
        assert_eq!(image.attribute("href"), Some(PNG));
    }

    #[test]
    fn icon_terminal_admission_keeps_forward_and_hoisted_defs_with_authored_css() {
        let body = concat!(
            r##"<filter><feImage href=" #shape " xlink:href="#shape"/></filter>"##,
            r##"<path d="M0 0h1v1z" aria-labelledby="label" style="transform:rotate(15deg); fill:url( '#paint' ); marker-end:url(#cap); stroke:rgb(0 0 0) !important"/>"##,
            r#"<defs><path id="shape" d="M0 0h1v1z"/><title id="label">Shape</title><linearGradient id="paint"><stop stop-color="red"/></linearGradient><marker id="cap"><path d="M0 0h1v1z"/></marker></defs>"#,
        );
        let json = serde_json::to_vec(&json!({
            "prefix": "test",
            "width": 16,
            "height": 16,
            "icons": {"icon": {"body": body}},
            "aliases": {"flipped": {"parent": "icon", "hFlip": true, "rotate": 1}}
        }))
        .unwrap();
        let registry = IconRegistry::from_packs([IconPack::new(&json)]).unwrap();

        for security_level in ["strict", "loose"] {
            let config = presentation_config(json!({"securityLevel": security_level}));
            for icon_name in ["test:icon", "test:flipped"] {
                let meter =
                    OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
                let rendered = render_icon(
                    &registry,
                    IconRenderRequest {
                        icon_name,
                        width_px: 16.0,
                        height_px: 16.0,
                        fallback_prefix: None,
                        id_scope: icon_id_scope_for_test(icon_name),
                        effective_config: &config,
                        work_meter: &meter,
                    },
                )
                .expect("icon-local defs and authored CSS are admitted")
                .unwrap();
                let document = roxmltree::Document::parse(&rendered).unwrap();
                let root = document.root_element();
                let defs = root
                    .children()
                    .find(|node| node.has_tag_name("defs"))
                    .unwrap();
                let id = |tag: &str| {
                    defs.children()
                        .find(|node| node.has_tag_name(tag))
                        .unwrap()
                        .attribute("id")
                        .unwrap()
                };
                let reference = root
                    .descendants()
                    .find(|node| node.has_tag_name("feImage"))
                    .unwrap();
                let href = format!("#{}", id("path"));
                assert_eq!(reference.attribute("href").unwrap().trim_ascii(), href);
                assert_eq!(
                    reference.attribute(("http://www.w3.org/1999/xlink", "href")),
                    Some(href.as_str())
                );
                let filter = reference.parent_element().unwrap();
                let painted = filter.next_sibling_element().unwrap();
                assert!(painted.has_tag_name("path"));
                assert_eq!(painted.attribute("aria-labelledby"), Some(id("title")));
                let style = format!(
                    "transform:rotate(15deg); fill:url( '#{}' ); marker-end:url(#{}); stroke:rgb(0 0 0) !important",
                    id("linearGradient"),
                    id("marker")
                );
                assert_eq!(painted.attribute("style"), Some(style.as_str()));
                if icon_name == "test:flipped" {
                    let transform = filter.parent_element().unwrap();
                    assert_eq!(transform.prev_sibling_element(), Some(defs));
                    assert_eq!(
                        transform.attribute("transform"),
                        Some("rotate(90 8 8) translate(16 0) scale(-1 1)")
                    );
                } else {
                    assert_eq!(painted.next_sibling_element(), Some(defs));
                }
                assert_eq!(meter.projected_svg_bytes(), rendered.len());
            }
        }
    }

    #[test]
    fn icon_terminal_admission_rejects_missing_local_targets_and_refunds_svg_bytes() {
        for security_level in ["strict", "loose"] {
            let stripped = render(
                r##"<use href="#unlisted"/>"##,
                security_level,
                RenderResourcePolicy::unbounded_for_trusted_input(),
            )
            .expect("the default sanitizer removes use and its reference");
            let document = roxmltree::Document::parse(&stripped).unwrap();
            assert!(document.root_element().first_element_child().is_none());

            for body in [
                r##"<filter><feImage href="#unlisted"/></filter>"##,
                r##"<filter><feImage xlink:href="#unlisted"/></filter>"##,
                r##"<path fill="url(#unlisted)"/>"##,
                r##"<path style="stroke:url('#unlisted') none"/>"##,
                r##"<path aria-labelledby="unlisted"/>"##,
            ] {
                let (result, work, svg_bytes) = render_repeated_with_usage(
                    body,
                    security_level,
                    1,
                    RenderResourcePolicy::unbounded_for_trusted_input(),
                );
                assert!(
                    matches!(&result, Err(crate::Error::InvalidIconOutput { message }) if message.contains("without a declaration")),
                    "{body}: {result:?}"
                );
                assert!(work > 0);
                assert_eq!(svg_bytes, 0);
            }
        }

        let error = render(
            r##"<path fill="url(#unlisted)"/><path/>"##,
            "strict",
            RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxSvgElements, 2)
                .unwrap(),
        )
        .unwrap_err();
        assert!(matches!(error, crate::Error::ResourceLimitExceeded(_)));
    }

    #[test]
    fn icon_terminal_admission_rejects_a_scoped_target_removed_by_sanitization() {
        let registry = registry_with_icon(
            r##"<path fill="url(#paint)"/><defs><linearGradient id="paint"><stop stop-color="red"/></linearGradient></defs>"##,
        );
        let config = presentation_config(json!({
            "securityLevel": "strict",
            "dompurifyConfig": {"FORBID_ATTR": ["id"]}
        }));
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let result = render_icon(
            &registry,
            IconRenderRequest {
                icon_name: "test:icon",
                width_px: 16.0,
                height_px: 16.0,
                fallback_prefix: None,
                id_scope: icon_id_scope_for_test("icon-scope"),
                effective_config: &config,
                work_meter: &meter,
            },
        );
        assert!(
            matches!(&result, Err(crate::Error::InvalidIconOutput { message }) if message.contains("without a declaration")),
            "{result:?}"
        );
        assert_eq!(meter.projected_svg_bytes(), 0);
    }

    #[test]
    fn icon_terminal_admission_rejects_resources_and_returns_unused_svg_bytes() {
        for level in ["strict", "loose"] {
            for body in [
                r#"<image href="/icons/placeholder.png"/>"#,
                r#"<filter><feImage href="icons/placeholder.png"/></filter>"#,
                r#"<image href="data:text/plain,placeholder"/>"#,
                r#"<path fill="url(paint.svg)"/>"#,
                r#"<path style="fill:url('paint.svg')"/>"#,
                r#"<path style="fill:rgb(0 0 0"/>"#,
                r#"<path style="behavior:none"/>"#,
                "<a><path/></a>",
            ] {
                let (result, work, svg_bytes) = render_repeated_with_usage(
                    body,
                    level,
                    1,
                    RenderResourcePolicy::unbounded_for_trusted_input(),
                );
                assert!(
                    matches!(result, Err(crate::Error::InvalidIconOutput { .. })),
                    "{body}: {result:?}"
                );
                assert!(work > 0);
                assert_eq!(svg_bytes, 0);
            }
        }
    }

    #[test]
    fn sanitizer_ceiling_covers_worst_case_attribute_quote_serialization() {
        let quote_count = 70 * 1024;
        let quotes = "\"".repeat(quote_count);
        let body = format!(r#"<path data-padding='{quotes}' d="M0 0h16v16H0z"/>"#);

        let rendered = render(
            &body,
            "strict",
            RenderResourcePolicy::unbounded_for_trusted_input(),
        )
        .expect("a valid admitted attribute must fit the source-backed sanitizer ceiling");

        assert_eq!(rendered.matches("&quot;").count(), quote_count);
    }

    #[test]
    fn icon_render_work_precharge_is_exact_and_includes_sanitizer_passes() {
        let body = r#"<g><path style="fill:rgb(32 64 128)" d="M0 0h16v16H0z"/></g>"#;
        let (_, used) = render_with_work_usage(
            body,
            "strict",
            RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        assert!(used > 0);

        let exact = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, used)
            .unwrap();
        assert!(render(body, "strict", exact).is_ok());

        let one_less = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, used - 1)
            .unwrap();
        let error = render(body, "strict", one_less)
            .expect_err("one work unit below the precharge must reject before rendering");
        assert!(matches!(error, crate::Error::ResourceLimitExceeded(_)));
    }

    #[test]
    fn repeated_maximum_body_precharges_aggregate_svg_and_work_exactly() {
        let maximum = usize::try_from(IconRegistryResourceLimitId::MaxBodyBytes.fixed_value())
            .expect("maximum icon body bytes fit usize");
        let prefix = r#"<path data-padding=""#;
        let suffix = r#"" d="M0 0H16V16H0z"/>"#;
        let body = format!(
            "{prefix}{}{suffix}",
            "x".repeat(maximum - prefix.len() - suffix.len())
        );
        assert_eq!(body.len(), maximum);

        let repetitions = 4;
        let (baseline, work, svg_bytes) = render_repeated_with_usage(
            &body,
            "strict",
            repetitions,
            RenderResourcePolicy::unbounded_for_trusted_input(),
        );
        assert_eq!(
            baseline.expect("maximum icon body renders").len(),
            repetitions
        );
        assert!(work > 0);
        assert!(svg_bytes >= maximum.checked_mul(repetitions).unwrap());

        let exact = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, work)
            .unwrap()
            .with_limit(ResourceLimitId::MaxSvgBytes, svg_bytes)
            .unwrap();
        assert!(
            render_repeated_with_usage(&body, "strict", repetitions, exact)
                .0
                .is_ok()
        );

        let svg_one_less = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, svg_bytes - 1)
            .unwrap();
        let error = render_repeated_with_usage(&body, "strict", repetitions, svg_one_less)
            .0
            .expect_err("aggregate SVG bytes plus one must fail before the final expansion");
        assert!(matches!(error, crate::Error::ResourceLimitExceeded(_)));

        let work_one_less = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, work - 1)
            .unwrap();
        let error = render_repeated_with_usage(&body, "strict", repetitions, work_one_less)
            .0
            .expect_err("aggregate icon work plus one must fail before the final expansion");
        assert!(matches!(error, crate::Error::ResourceLimitExceeded(_)));
    }
}
