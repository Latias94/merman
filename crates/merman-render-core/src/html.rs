//! Caller-owned HTML parsing, serialization, and operation controls.

use std::cell::Cell;

use merman_markup::sanitize::{SanitizeFailure, SanitizeOutputSink};
use merman_model::OperationPhase;

use crate::resources::{OperationWorkError, OperationWorkMeter, ResourceLimitPhase};

/// Let measured HTML labels paint glyph overhangs in browsers and static exports.
pub const HTML_LABEL_FOREIGN_OBJECT_OVERFLOW_ATTR: &str = r#" style="overflow: visible;""#;

/// Returns whether a label viewport still has positive area after canonical SVG number formatting.
pub fn html_label_has_positive_area(width: f64, height: f64) -> bool {
    crate::number_format::canonicalize_number(width) > 0.0
        && crate::number_format::canonicalize_number(height) > 0.0
}

pub fn html_label_overflow_attr(allow_overflow: bool, width: f64, height: f64) -> &'static str {
    if allow_overflow && html_label_has_positive_area(width, height) {
        HTML_LABEL_FOREIGN_OBJECT_OVERFLOW_ATTR
    } else {
        ""
    }
}

#[derive(Debug, Clone)]
pub enum HtmlOutputError {
    Limit { attempted: usize },
    Allocation,
    Operation(OperationWorkError),
}

#[derive(Debug, Clone, Copy)]
pub struct HtmlSanitizeSink<'a> {
    max: usize,
    work_meter: &'a OperationWorkMeter,
    parse_work: &'a Cell<usize>,
    phase: OperationPhase,
}

impl<'a> HtmlSanitizeSink<'a> {
    pub const fn new(
        max: usize,
        work_meter: &'a OperationWorkMeter,
        parse_work: &'a Cell<usize>,
        phase: OperationPhase,
    ) -> Self {
        Self {
            max,
            work_meter,
            parse_work,
            phase,
        }
    }

    pub fn checked_len(&self, current: usize, additional: usize) -> Result<usize, HtmlOutputError> {
        let attempted = current
            .checked_add(additional)
            .ok_or(HtmlOutputError::Limit {
                attempted: usize::MAX,
            })?;
        if attempted > self.max {
            return Err(HtmlOutputError::Limit { attempted });
        }
        Ok(attempted)
    }
}

impl SanitizeOutputSink for HtmlSanitizeSink<'_> {
    type Error = HtmlOutputError;

    fn checkpoint(&self) -> Result<(), Self::Error> {
        self.work_meter
            .checkpoint(self.phase)
            .map_err(HtmlOutputError::Operation)
    }

    fn charge_parse_work(&self, additional: usize) -> Result<(), Self::Error> {
        self.work_meter
            .charge_work(additional, self.phase)
            .map_err(HtmlOutputError::Operation)
    }

    fn check_parse_storage(
        &self,
        input_bytes: usize,
        nodes: usize,
        retained_bytes: usize,
    ) -> Result<(), Self::Error> {
        const BYTES_PER_WORK_UNIT: usize = 256;
        if nodes == 0 {
            self.parse_work.set(0);
        }
        // Charge the parser's input, nodes, and transient storage before tree growth. Temporary
        // tree storage does not belong to the final prepared-artifact retained-byte ledger.
        let work = input_bytes
            .div_ceil(BYTES_PER_WORK_UNIT)
            .checked_add(nodes)
            .and_then(|work| work.checked_add(retained_bytes.div_ceil(BYTES_PER_WORK_UNIT)))
            .ok_or_else(|| HtmlOutputError::Operation(self.work_meter.arithmetic_overflow()))?;
        let additional = work.saturating_sub(self.parse_work.get());
        self.charge_parse_work(additional)?;
        self.parse_work.set(work);
        Ok(())
    }

    fn checked_output_len(&self, current: usize, additional: usize) -> Result<usize, Self::Error> {
        self.checked_len(current, additional)
    }

    fn string_with_capacity(&self, capacity: usize) -> Result<String, Self::Error> {
        self.checked_len(0, capacity)?;
        let mut output = String::new();
        output
            .try_reserve_exact(capacity)
            .map_err(|_| HtmlOutputError::Allocation)?;
        Ok(output)
    }

    fn output_buffer(&self, input_len: usize) -> Result<Vec<u8>, Self::Error> {
        self.checked_len(0, input_len)?;
        let mut output = Vec::new();
        output
            .try_reserve_exact(input_len)
            .map_err(|_| HtmlOutputError::Allocation)?;
        Ok(output)
    }

    fn push_output_chunk(&self, output: &mut Vec<u8>, chunk: &[u8]) -> Result<(), Self::Error> {
        self.checked_len(output.len(), chunk.len())?;
        output
            .try_reserve(chunk.len())
            .map_err(|_| HtmlOutputError::Allocation)?;
        output.extend_from_slice(chunk);
        Ok(())
    }
}

pub fn resolve_svg_fragment(
    result: Result<String, SanitizeFailure<HtmlOutputError>>,
    work_meter: &OperationWorkMeter,
) -> crate::Result<String> {
    match result {
        Ok(fragment) => Ok(fragment),
        Err(SanitizeFailure::Output(HtmlOutputError::Operation(error))) => Err(error.into()),
        Err(SanitizeFailure::Output(HtmlOutputError::Limit { attempted })) => {
            work_meter.preflight_svg_byte_count(
                attempted,
                ResourceLimitPhase::SvgOutput,
                OperationPhase::Emit,
            )?;
            Ok(String::new())
        }
        // Preserve the compatibility string wrappers' fail-closed allocation/input behavior.
        Err(_) => Ok(String::new()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resources::{RenderResourcePolicy, ResourceLimitId};

    fn loose_config() -> merman_model::MermaidConfig {
        merman_model::MermaidConfig::from_value(serde_json::json!({
            "securityLevel": "loose"
        }))
    }

    #[test]
    fn svg_fragment_parser_reports_emit_work_rejection() {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 1)
            .unwrap();
        let meter = OperationWorkMeter::new(policy);
        let parse_work = Cell::new(0);
        let sink = HtmlSanitizeSink::new(4096, &meter, &parse_work, OperationPhase::Emit);
        let result = merman_markup::sanitize::sanitize_xhtml_with_sink(
            "<b>label</b>",
            &loose_config(),
            &sink,
        );
        let error = resolve_svg_fragment(result, &meter)
            .expect_err("tree allocation must obey the operation work ceiling");
        assert!(matches!(error, crate::Error::ResourceLimitExceeded(_)));
        assert_eq!(meter.projected_svg_bytes(), 0);
    }

    #[test]
    fn configured_sanitizer_lists_charge_work_before_parsing_the_fragment() {
        let config = merman_model::MermaidConfig::from_value(serde_json::json!({
            "securityLevel": "loose",
            "dompurifyConfig": { "ADD_TAGS": ["strong", "em"] },
        }));
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 2)
            .unwrap();
        let meter = OperationWorkMeter::new(policy);
        let parse_work = Cell::new(0);
        let sink = HtmlSanitizeSink::new(4096, &meter, &parse_work, OperationPhase::Emit);
        let result = merman_markup::sanitize::sanitize_xhtml_with_sink(
            "<strong>label</strong>",
            &config,
            &sink,
        );
        assert!(matches!(
            resolve_svg_fragment(result, &meter),
            Err(crate::Error::ResourceLimitExceeded(error)) if error.limit == "max_layout_work_units"
        ));
        assert_eq!(meter.used(), 1);
        assert_eq!(meter.projected_svg_bytes(), 0);
    }

    #[test]
    fn html5_ancestor_scans_obey_the_operation_work_budget() {
        for phase in [
            OperationPhase::Semantic,
            OperationPhase::Layout,
            OperationPhase::Emit,
        ] {
            let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 50_000)
                .unwrap();
            let span = format!("{}label{}", "<span>".repeat(512), "</span>".repeat(512));
            let meter = OperationWorkMeter::new(policy);
            let parse_work = Cell::new(0);
            let sink = HtmlSanitizeSink::new(usize::MAX, &meter, &parse_work, phase);
            assert_eq!(
                merman_markup::sanitize::sanitize_xhtml_with_sink(&span, &loose_config(), &sink)
                    .unwrap(),
                span,
            );

            let div = format!("{}label{}", "<div>".repeat(512), "</div>".repeat(512));
            let meter = OperationWorkMeter::new(policy);
            let parse_work = Cell::new(0);
            let sink = HtmlSanitizeSink::new(usize::MAX, &meter, &parse_work, phase);
            let result =
                merman_markup::sanitize::sanitize_xhtml_with_sink(&div, &loose_config(), &sink);
            let error = resolve_svg_fragment(result, &meter)
                .expect_err("ancestor scans must count against the existing work ceiling");
            let crate::Error::ResourceLimitExceeded(limit) = error else {
                panic!("expected work resource limit");
            };
            assert_eq!(limit.limit, "max_layout_work_units");
            assert!(meter.used() <= 50_000);
            assert_eq!(meter.projected_svg_bytes(), 0);
            assert!(meter.checkpoint(phase).is_err());
        }
    }

    #[test]
    fn html5_ancestor_scan_work_preserves_cancellation() {
        struct CancelDuringScan<'a> {
            inner: HtmlSanitizeSink<'a>,
            control: &'a merman_model::OperationControl,
            scanned: Cell<usize>,
        }
        impl SanitizeOutputSink for CancelDuringScan<'_> {
            type Error = HtmlOutputError;
            fn checkpoint(&self) -> Result<(), Self::Error> {
                self.inner.checkpoint()
            }
            fn charge_parse_work(&self, additional: usize) -> Result<(), Self::Error> {
                self.scanned.set(self.scanned.get() + additional);
                if self.scanned.get() >= 4096 {
                    self.control.cancel();
                }
                self.inner.charge_parse_work(additional)
            }
            fn check_parse_storage(
                &self,
                input: usize,
                nodes: usize,
                retained: usize,
            ) -> Result<(), Self::Error> {
                self.inner.check_parse_storage(input, nodes, retained)
            }
            fn checked_output_len(
                &self,
                current: usize,
                additional: usize,
            ) -> Result<usize, Self::Error> {
                self.inner.checked_output_len(current, additional)
            }
            fn string_with_capacity(&self, capacity: usize) -> Result<String, Self::Error> {
                self.inner.string_with_capacity(capacity)
            }
            fn output_buffer(&self, len: usize) -> Result<Vec<u8>, Self::Error> {
                self.inner.output_buffer(len)
            }
            fn push_output_chunk(
                &self,
                output: &mut Vec<u8>,
                chunk: &[u8],
            ) -> Result<(), Self::Error> {
                self.inner.push_output_chunk(output, chunk)
            }
        }
        for phase in [OperationPhase::Layout, OperationPhase::Emit] {
            let control = merman_model::OperationControl::new();
            let meter = OperationWorkMeter::new_with_control(
                RenderResourcePolicy::unbounded_for_trusted_input(),
                control.clone(),
            );
            let parse_work = Cell::new(0);
            let sink = CancelDuringScan {
                inner: HtmlSanitizeSink::new(usize::MAX, &meter, &parse_work, phase),
                control: &control,
                scanned: Cell::new(0),
            };
            let source = format!("{}label{}", "<div>".repeat(512), "</div>".repeat(512));
            let result =
                merman_markup::sanitize::sanitize_xhtml_with_sink(&source, &loose_config(), &sink);
            let error = resolve_svg_fragment(result, &meter).expect_err("scan cancellation");
            let crate::Error::Cancelled(cancelled) = error else {
                panic!("expected parser cancellation");
            };
            assert_eq!(cancelled.phase, phase);
            assert_eq!(
                meter.checkpoint(phase),
                Err(OperationWorkError::Cancelled(cancelled))
            );
            assert_eq!(meter.projected_svg_bytes(), 0);
        }
    }

    #[test]
    fn html5_svg_long_attribute_values_fit_the_bounded_tokenizer_charge() {
        let policy = RenderResourcePolicy::trusted_native()
            .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 125_000)
            .unwrap();
        let meter = OperationWorkMeter::new(policy);
        let parse_work = Cell::new(0);
        let sink = HtmlSanitizeSink::new(usize::MAX, &meter, &parse_work, OperationPhase::Layout);
        let config = merman_model::config::MermaidConfig::from_value(serde_json::json!({
            "htmlLabels": true,
            "securityLevel": "strict",
        }));
        let path = format!(r#"<path d="M0 0{}"></path>"#, "L1 1".repeat(1_000));
        let prefix = r#"<div><b>Value</b><svg xmlns="http://www.w3.org/2000/svg">"#;
        let input = format!("{prefix}{path}{path}</svg></div>");

        let projected = merman_markup::sanitize::sanitize_xhtml_with_sink(&input, &config, &sink)
            .expect("both strict sanitizer passes fit the layout work ceiling");
        assert_eq!(projected, input);
    }

    #[test]
    fn html5_internal_scans_keep_the_callers_resource_error() {
        let formatting = (0..512)
            .map(|index| format!("<b data-i=\"{index}\">"))
            .collect::<String>();
        let attributes = (0..512)
            .map(|index| format!(" data-a{index}=\"x\""))
            .collect::<String>();
        let adjacent_attributes = (0..512)
            .map(|index| format!(r#"a{index}="""#))
            .collect::<String>();
        let inputs = [
            format!("{}label{}", "<div>".repeat(4096), "</div>".repeat(4096)),
            format!("{formatting}label{}", "</b>".repeat(512)),
            format!("<span{attributes}>label</span>"),
            format!("<span {adjacent_attributes}>label</span>"),
        ];
        for phase in [OperationPhase::Layout, OperationPhase::Emit] {
            for input in &inputs {
                let policy = RenderResourcePolicy::unbounded_for_trusted_input()
                    .with_limit(ResourceLimitId::MaxLayoutWorkUnits, 4096)
                    .unwrap();
                let meter = OperationWorkMeter::new(policy);
                let parse_work = Cell::new(0);
                let sink = HtmlSanitizeSink::new(usize::MAX, &meter, &parse_work, phase);
                let result = merman_markup::sanitize::sanitize_xhtml_with_sink(
                    input,
                    &loose_config(),
                    &sink,
                );
                let error = resolve_svg_fragment(result, &meter)
                    .expect_err("internal parser scans must not become successful empty labels");
                let crate::Error::ResourceLimitExceeded(limit) = error else {
                    panic!("expected caller-owned resource error");
                };
                assert_eq!(limit.limit, "max_layout_work_units");
                assert_eq!(meter.projected_svg_bytes(), 0);

                let meter =
                    OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
                let parse_work = Cell::new(0);
                let sink = HtmlSanitizeSink::new(usize::MAX, &meter, &parse_work, phase);
                let output = merman_markup::sanitize::sanitize_xhtml_with_sink(
                    input,
                    &loose_config(),
                    &sink,
                )
                .expect("trusted caller does not inherit the core string wrapper ceiling");
                assert!(output.contains("label"));
            }
        }
    }

    #[test]
    fn svg_context_parser_preserves_emit_cancellation() {
        struct CancelOnSecondParse<'a> {
            inner: HtmlSanitizeSink<'a>,
            control: &'a merman_model::OperationControl,
            epochs: Cell<usize>,
        }
        impl SanitizeOutputSink for CancelOnSecondParse<'_> {
            type Error = HtmlOutputError;
            fn checkpoint(&self) -> Result<(), Self::Error> {
                self.inner.checkpoint()
            }
            fn charge_parse_work(&self, additional: usize) -> Result<(), Self::Error> {
                self.inner.charge_parse_work(additional)
            }
            fn check_parse_storage(
                &self,
                input: usize,
                nodes: usize,
                retained: usize,
            ) -> Result<(), Self::Error> {
                if nodes == 0 && retained == 0 {
                    self.epochs.set(self.epochs.get() + 1);
                    if self.epochs.get() == 2 {
                        self.control.cancel();
                    }
                }
                self.inner.check_parse_storage(input, nodes, retained)
            }
            fn checked_output_len(
                &self,
                current: usize,
                additional: usize,
            ) -> Result<usize, Self::Error> {
                self.inner.checked_output_len(current, additional)
            }
            fn string_with_capacity(&self, capacity: usize) -> Result<String, Self::Error> {
                self.inner.string_with_capacity(capacity)
            }
            fn output_buffer(&self, len: usize) -> Result<Vec<u8>, Self::Error> {
                self.inner.output_buffer(len)
            }
            fn push_output_chunk(
                &self,
                output: &mut Vec<u8>,
                chunk: &[u8],
            ) -> Result<(), Self::Error> {
                self.inner.push_output_chunk(output, chunk)
            }
        }
        let control = merman_model::OperationControl::new();
        let meter = OperationWorkMeter::new_with_control(
            RenderResourcePolicy::unbounded_for_trusted_input(),
            control.clone(),
        );
        let parse_work = Cell::new(0);
        let sink = CancelOnSecondParse {
            inner: HtmlSanitizeSink::new(usize::MAX, &meter, &parse_work, OperationPhase::Emit),
            control: &control,
            epochs: Cell::new(0),
        };
        let result = merman_markup::sanitize::sanitize_xhtml_in_svg_context_with_sink(
            &"<span>label</span>".repeat(64),
            &loose_config(),
            &sink,
        );
        let error = resolve_svg_fragment(result, &meter)
            .expect_err("both Architecture parsing stages share the operation controls");
        assert_eq!(
            sink.epochs.get(),
            2,
            "HTML sanitization completed before SVG parsing was canceled"
        );
        let crate::Error::Cancelled(cancelled) = error else {
            panic!("expected parser cancellation");
        };
        assert_eq!(cancelled.phase, OperationPhase::Emit);
        assert_eq!(
            meter.checkpoint(OperationPhase::Layout),
            Err(OperationWorkError::Cancelled(cancelled)),
        );
        assert_eq!(meter.projected_svg_bytes(), 0);
    }

    #[test]
    fn repeated_parse_epochs_charge_work_without_reserving_svg_bytes() {
        let meter = OperationWorkMeter::new(RenderResourcePolicy::unbounded_for_trusted_input());
        let parse_work = Cell::new(0);
        let sink = HtmlSanitizeSink::new(4096, &meter, &parse_work, OperationPhase::Emit);
        let config = loose_config();
        let input = "<b>label</b>";
        merman_markup::sanitize::sanitize_xhtml_with_sink(input, &config, &sink).unwrap();
        let first = meter.used();
        merman_markup::sanitize::sanitize_xhtml_with_sink(input, &config, &sink).unwrap();
        assert!(first > 0);
        assert_eq!(meter.used(), first * 2);
        assert_eq!(meter.projected_svg_bytes(), 0);
    }

    #[test]
    fn local_output_limit_maps_to_existing_svg_terminal() {
        let policy = RenderResourcePolicy::unbounded_for_trusted_input()
            .with_limit(ResourceLimitId::MaxSvgBytes, 1)
            .unwrap();
        let meter = OperationWorkMeter::new(policy);
        let parse_work = Cell::new(0);
        let sink = HtmlSanitizeSink::new(1, &meter, &parse_work, OperationPhase::Emit);
        let result = merman_markup::sanitize::sanitize_xhtml_with_sink(
            "<b>label</b>",
            &loose_config(),
            &sink,
        );
        let error = resolve_svg_fragment(result, &meter)
            .expect_err("local fragment growth must preserve SVG limit classification");
        let crate::Error::ResourceLimitExceeded(error) = error else {
            panic!("expected SVG resource limit");
        };
        assert_eq!(error.limit, "max_svg_bytes");
        assert_eq!(meter.projected_svg_bytes(), 0);
    }

    #[test]
    fn html_label_overflow_matches_canonical_formatted_area() {
        assert_eq!(
            html_label_overflow_attr(true, 12.0, 24.0),
            HTML_LABEL_FOREIGN_OBJECT_OVERFLOW_ATTR
        );
        assert_eq!(html_label_overflow_attr(false, 12.0, 24.0), "");
        assert_eq!(html_label_overflow_attr(true, 0.0, 24.0), "");
        assert_eq!(html_label_overflow_attr(true, 0.0000005, 24.0), "");
        assert_eq!(html_label_overflow_attr(true, 12.0, 0.0000005), "");
        assert_eq!(html_label_overflow_attr(true, f64::NAN, 24.0), "");
    }
}
