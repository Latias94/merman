use super::PreprocessedSource;
use crate::source_span::line_content_end;
use crate::{EditorSemanticFacts, OperationControl, OperationControlResult};

pub(super) fn editor_evidence_line_end(source: &str, end: usize) -> usize {
    let end = end.min(source.len());
    let newline_start = end
        .checked_sub(1)
        .filter(|index| source.as_bytes().get(*index) == Some(&b'\n'))
        .unwrap_or(end);
    line_content_end(source, newline_start)
}

impl PreprocessedSource<'_> {
    pub(crate) fn remap_editor_facts_controlled(
        &self,
        facts: &mut EditorSemanticFacts,
        control: &OperationControl,
    ) -> OperationControlResult<()> {
        self.prepare_span_mapping_controlled(control)?;
        let original_symbol_count = facts.symbols.len();
        let mut remapped_symbols = Vec::with_capacity(original_symbol_count);
        for (index, mut symbol) in std::mem::take(&mut facts.symbols).into_iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            let Some(span) = self
                .try_map_span(symbol.span)
                .or_else(|| self.try_map_enclosing_span(symbol.span))
            else {
                continue;
            };
            let Some(selection) = self.try_map_span(symbol.selection) else {
                continue;
            };
            symbol.span = span;
            symbol.selection = selection;
            remapped_symbols.push(symbol);
        }
        facts.symbols = remapped_symbols;

        for warnings in facts.warning_facts.chunks_mut(128) {
            control.checkpoint()?;
            for warning in warnings {
                let parser_span = warning.span;
                self.remap_warning_fact_spans(warning);
                // The reported statement can enclose a removed comment or directive.
                // Only its display range may include the deleted text.
                warning.span = warning
                    .span
                    .or_else(|| self.try_map_enclosing_span(parser_span?));
            }
        }
        let mut dropped_diagnostic_spans = 0usize;
        for (index, diagnostic) in facts.diagnostics.iter_mut().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            if let Some(span) = diagnostic.span {
                diagnostic.span = self.try_map_span(span);
                dropped_diagnostic_spans += usize::from(diagnostic.span.is_none());
            }
        }
        let original_expected_count = facts.expected_syntax.len();
        let mut remapped_expected = Vec::with_capacity(original_expected_count);
        for (index, mut expected) in std::mem::take(&mut facts.expected_syntax)
            .into_iter()
            .enumerate()
        {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            if let Some(span) = self.try_map_span(expected.span) {
                expected.span = span;
                remapped_expected.push(expected);
            }
        }
        facts.expected_syntax = remapped_expected;

        let dropped_symbols = original_symbol_count - facts.symbols.len();
        let dropped_expected = original_expected_count - facts.expected_syntax.len();
        let dropped_spans = dropped_symbols + dropped_expected + dropped_diagnostic_spans;
        if dropped_spans > 0 {
            facts.mark_recovered_with_diagnostic(
                format!(
                    "dropped {dropped_spans} editor fact span(s) that crossed a preprocessing edit"
                ),
                None,
            );
        }
        control.checkpoint()
    }

    #[cfg(feature = "compat-json")]
    pub(crate) fn finish_editor_semantic_facts(
        &self,
        facts: EditorSemanticFacts,
        diagram_type: &str,
        control: &OperationControl,
    ) -> OperationControlResult<EditorSemanticFacts> {
        self.finish_editor_semantic_facts_with_demand(
            facts,
            diagram_type,
            crate::family::EditorFactsDemand::Capture,
            control,
        )
    }

    pub(crate) fn finish_editor_semantic_facts_with_demand(
        &self,
        mut facts: EditorSemanticFacts,
        diagram_type: &str,
        demand: crate::family::EditorFactsDemand,
        control: &OperationControl,
    ) -> OperationControlResult<EditorSemanticFacts> {
        let family_directive_prefixes = std::mem::take(&mut facts.directive_prefixes);
        self.remap_editor_facts_controlled(&mut facts, control)?;
        facts.family_semantics = crate::family::diagram_type_editor_semantics(diagram_type)
            .expect("built-in semantic facts have typed editor family semantics");
        if !demand.captures_rich() {
            facts.retain_recovery_facts();
            return Ok(facts);
        }
        for expected in self.global_expected_syntax().chunks(128) {
            control.checkpoint()?;
            facts.expected_syntax.extend_from_slice(expected);
        }
        facts.finalize_expected_syntax_controlled(control)?;
        for (index, prefix) in self.global_directive_prefixes().iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            facts.push_directive_prefix(prefix.clone());
        }
        for (index, prefix) in family_directive_prefixes.into_iter().enumerate() {
            if index % 128 == 0 {
                control.checkpoint()?;
            }
            facts.push_directive_prefix(prefix);
        }
        control.checkpoint()?;
        Ok(facts)
    }
}

#[cfg(all(test, feature = "lean-presentation"))]
mod tests {
    use super::*;
    use crate::{EditorSemanticKind, EditorSemanticSymbol, SourceSpan};

    #[test]
    fn statement_context_can_enclose_deleted_comments_while_selection_stays_exact() {
        let original = "journey\r\ntitle\r\n%% Removed\r\nPlan\r\nPay:4:Actor\r\n";
        let engine = crate::MermaidEngine::new();
        let source = crate::preprocess::preprocess_diagram_with_known_type(
            original,
            engine.registry(),
            None,
        )
        .unwrap()
        .source;
        let start = source.text().find("title").unwrap();
        let selection = source.text().find("Plan").unwrap();
        let mut facts = EditorSemanticFacts::new();
        facts.push_symbol(EditorSemanticSymbol::payload(
            "Plan",
            Some("journey title".to_string()),
            EditorSemanticKind::String,
            SourceSpan::new(start, selection + 4),
            SourceSpan::new(selection, selection + 4),
        ));
        source
            .remap_editor_facts_controlled(&mut facts, &OperationControl::new())
            .unwrap();
        assert!(facts.diagnostics.is_empty());
        assert_eq!(facts.symbols.len(), 1);
        let symbol = &facts.symbols[0];
        assert_eq!(
            &original[symbol.selection.start..symbol.selection.end],
            "Plan"
        );
        assert_eq!(
            &original[symbol.span.start..symbol.span.end],
            "title\r\n%% Removed\r\nPlan"
        );
    }
}
