mod order;
mod yaml;

use crate::repair::{
    ConfigMigrationEvidence, MAX_CONFIG_MIGRATION_FIX_EDITS, MAX_CONFIG_MIGRATION_FIX_WEIGHT_BYTES,
    MAX_FRONTMATTER_MIGRATION_INPUT_BYTES, MAX_FRONTMATTER_MIGRATION_MATERIALIZED_BYTES,
    MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH, MAX_FRONTMATTER_MIGRATION_OUTPUT_BYTES,
    MigrationFrontmatterEdit,
};
use crate::{
    AnalysisCancellationToken, AnalysisCancelled, DiagnosticFix, DiagnosticFixEdit, SourceMap,
};
#[cfg(test)]
use merman_core::preprocess::SourceConfigEvidence;
use merman_core::preprocess::{FrontmatterRewrite, source_config_rewrite_order_controlled};
#[cfg(test)]
use merman_core::preprocess::{parse_frontmatter_yaml_fields, split_frontmatter_block};
use merman_model::{MermaidConfig, SourceSpan};
use order::OrderedYaml;
use serde_json::Value;
use yaml::{WriteFailure, YamlWriter};

const REWRITE_SCAN_CHECKPOINT_BYTES: usize = 4 * 1024;

struct BoundedMigrationConfig(Value);

impl BoundedMigrationConfig {
    fn capture(
        config: &MermaidConfig,
        cancellation: &AnalysisCancellationToken,
    ) -> Result<Option<Self>, AnalysisCancelled> {
        config
            .clone_value_bounded_controlled(
                MAX_CONFIG_MIGRATION_FIX_WEIGHT_BYTES,
                MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH,
                cancellation.operation_control(),
            )
            .map_err(|_| AnalysisCancelled)
            .map(|config| config.map(Self))
    }

    fn into_value(self) -> Value {
        self.0
    }
}

pub(crate) fn materialize_config_migration_cancellable(
    evidence: &ConfigMigrationEvidence,
    cancellation: &AnalysisCancellationToken,
) -> Result<Option<DiagnosticFix>, AnalysisCancelled> {
    cancellation.checkpoint()?;
    if evidence.removals.is_empty() {
        return Ok(None);
    }
    let Some(config) = BoundedMigrationConfig::capture(&evidence.authored_config, cancellation)?
    else {
        return Ok(None);
    };
    frontmatter_config_fix_cancellable(
        evidence.source_map.source(),
        &evidence.source_map,
        config,
        evidence,
        evidence.removals.clone(),
        "Move init directive config into frontmatter",
        cancellation,
    )
}

#[cfg(test)]
fn init_directives_to_frontmatter_fix_cancellable(
    _source: &str,
    source_map: &SourceMap,
    config: &MermaidConfig,
    source_config: &SourceConfigEvidence,
    cancellation: &AnalysisCancellationToken,
) -> Result<Option<DiagnosticFix>, AnalysisCancelled> {
    let Some(evidence) =
        ConfigMigrationEvidence::capture(source_map, config, source_config, cancellation)?
    else {
        return Ok(None);
    };
    materialize_config_migration_cancellable(&evidence, cancellation)
}

#[cfg(test)]
pub(crate) fn init_directives_to_frontmatter_fix(
    source: &str,
    source_map: &SourceMap,
    config: &MermaidConfig,
) -> Option<DiagnosticFix> {
    let cancellation = AnalysisCancellationToken::new();
    let evidence = crate::test_support::capture_source_config_evidence(source);
    init_directives_to_frontmatter_fix_cancellable(
        source,
        source_map,
        config,
        &evidence,
        &cancellation,
    )
    .expect("a private analysis cancellation token cannot be cancelled")
}

fn frontmatter_config_fix_cancellable(
    source: &str,
    source_map: &SourceMap,
    config: BoundedMigrationConfig,
    evidence: &ConfigMigrationEvidence,
    removals: Vec<SourceSpan>,
    title: &'static str,
    cancellation: &AnalysisCancellationToken,
) -> Result<Option<DiagnosticFix>, AnalysisCancelled> {
    cancellation.checkpoint()?;
    let Some(frontmatter) =
        frontmatter_config_edit_cancellable(source, config, evidence, cancellation)?
    else {
        return Ok(None);
    };
    let inserts = frontmatter.span.start == frontmatter.span.end;
    let folds_first_removal = inserts
        && removals
            .first()
            .is_some_and(|first_removal| first_removal.start == frontmatter.span.start);
    let required_edits = removals
        .len()
        .saturating_add(usize::from(!folds_first_removal));
    if required_edits > MAX_CONFIG_MIGRATION_FIX_EDITS {
        return Ok(None);
    }
    let mut removals = removals.into_iter();
    let mut first_removal = removals.next();
    cancellation.checkpoint()?;

    let mut edits = Vec::new();
    if inserts {
        if first_removal
            .as_ref()
            .is_some_and(|span| span.start == frontmatter.span.start)
        {
            let removal = first_removal
                .take()
                .expect("the matching first removal was checked above");
            let Ok(span) = source_map.span_cancellable(removal.start, removal.end, cancellation)?
            else {
                return Ok(None);
            };
            edits.push(DiagnosticFixEdit::new(span, frontmatter.replacement));
        } else {
            let Ok(span) = source_map.span_cancellable(
                frontmatter.span.start,
                frontmatter.span.end,
                cancellation,
            )?
            else {
                return Ok(None);
            };
            edits.push(DiagnosticFixEdit::new(span, frontmatter.replacement));
        }
    } else {
        let Ok(span) = source_map.span_cancellable(
            frontmatter.span.start,
            frontmatter.span.end,
            cancellation,
        )?
        else {
            return Ok(None);
        };
        edits.push(DiagnosticFixEdit::new(span, frontmatter.replacement));
    }

    for removal in first_removal.into_iter().chain(removals) {
        let Ok(span) = source_map.span_cancellable(removal.start, removal.end, cancellation)?
        else {
            return Ok(None);
        };
        edits.push(DiagnosticFixEdit::new(span, ""));
    }

    cancellation.checkpoint()?;
    Ok(Some(DiagnosticFix::new(title, edits).preferred()))
}

#[cfg(test)]
pub(crate) fn frontmatter_config_fix(
    source: &str,
    source_map: &SourceMap,
    config: Value,
    removals: Vec<SourceSpan>,
    title: &'static str,
) -> Option<DiagnosticFix> {
    let cancellation = AnalysisCancellationToken::new();
    let config = MermaidConfig::from_value(config);
    let source_config = crate::test_support::capture_source_config_evidence(source);
    let evidence =
        ConfigMigrationEvidence::capture(source_map, &config, &source_config, &cancellation)
            .expect("a private analysis cancellation token cannot be cancelled")?;
    let config = BoundedMigrationConfig::capture(&config, &cancellation)
        .expect("a private analysis cancellation token cannot be cancelled")?;
    frontmatter_config_fix_cancellable(
        source,
        source_map,
        config,
        &evidence,
        removals,
        title,
        &cancellation,
    )
    .expect("a private analysis cancellation token cannot be cancelled")
}

struct FrontmatterEdit {
    span: SourceSpan,
    replacement: String,
}

fn frontmatter_config_edit_cancellable(
    source: &str,
    config: BoundedMigrationConfig,
    evidence: &ConfigMigrationEvidence,
    cancellation: &AnalysisCancellationToken,
) -> Result<Option<FrontmatterEdit>, AnalysisCancelled> {
    let config = config.into_value();
    let frontmatter = match evidence
        .frontmatter
        .as_ref()
        .map(|frontmatter| &frontmatter.edit)
    {
        Some(MigrationFrontmatterEdit::Replace(replacement)) => FrontmatterRewrite::Replace {
            frontmatter: replacement,
            config: &config,
        },
        Some(MigrationFrontmatterEdit::Insert(order)) => FrontmatterRewrite::Insert {
            frontmatter: Some(order),
            config: &config,
        },
        None => FrontmatterRewrite::Insert {
            frontmatter: None,
            config: &config,
        },
    };
    let Some(order) = source_config_rewrite_order_controlled(
        source,
        frontmatter,
        &evidence.directive_spans,
        evidence.legacy_init_namespace,
        MAX_FRONTMATTER_MIGRATION_INPUT_BYTES.min(MAX_FRONTMATTER_MIGRATION_MATERIALIZED_BYTES),
        MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH,
        cancellation.operation_control(),
    )
    .map_err(|_| AnalysisCancelled)?
    else {
        return Ok(None);
    };
    if let Some(authored_config) = order
        .frontmatter_config
        .as_ref()
        .and_then(|config| config.value.as_object())
    {
        for (index, key) in authored_config.keys().enumerate() {
            if index.is_multiple_of(128) {
                cancellation.checkpoint()?;
            }
            if config.get(key).is_none() {
                return Ok(None);
            }
        }
    }
    let config = OrderedYaml::config(&config, &order);
    let Some(frontmatter_evidence) = evidence.frontmatter.as_ref() else {
        let insert_span = evidence.config_insert_span;
        if insert_span.start != insert_span.end || insert_span.end > source.len() {
            return Ok(None);
        }
        let newline = newline_for_source_cancellable(source, cancellation)?;
        let Some(body) = write_config_cancellable(&config, false, cancellation)? else {
            return Ok(None);
        };
        let replacement = frontmatter_document_cancellable(&body, newline, cancellation)?;
        return Ok(replacement.map(|replacement| FrontmatterEdit {
            span: insert_span,
            replacement,
        }));
    };
    let full_span = frontmatter_evidence.full_span;
    let frontmatter_source = &source[full_span.start..full_span.end];
    let newline = newline_for_source_cancellable(frontmatter_source, cancellation)?;
    let indent = &frontmatter_evidence.indent;
    let (span, replacement) = match &frontmatter_evidence.edit {
        MigrationFrontmatterEdit::Insert(_) => {
            let insert_span = evidence.config_insert_span;
            if insert_span.start != insert_span.end || insert_span.end > source.len() {
                return Ok(None);
            }
            let Some(body) = write_config_cancellable(&config, false, cancellation)? else {
                return Ok(None);
            };
            let replacement = frontmatter_config_insertion_cancellable(
                source,
                frontmatter_evidence.body_span,
                indent,
                &body,
                newline,
                cancellation,
            )?;
            (insert_span, replacement)
        }
        MigrationFrontmatterEdit::Replace(replacement) => {
            let Some(value) = write_config_cancellable(&config, true, cancellation)? else {
                return Ok(None);
            };
            let text = frontmatter_body_with_indent_cancellable(
                &value,
                "",
                indent,
                newline,
                cancellation,
            )?;
            (replacement.value_span(), text)
        }
    };
    cancellation.checkpoint()?;
    Ok(replacement.map(|replacement| FrontmatterEdit { span, replacement }))
}

fn frontmatter_config_insertion_cancellable(
    source: &str,
    body_span: SourceSpan,
    indent: &str,
    body: &str,
    newline: &str,
    cancellation: &AnalysisCancellationToken,
) -> Result<Option<String>, AnalysisCancelled> {
    let Some(indented_body) =
        frontmatter_body_with_indent_cancellable(body, indent, indent, newline, cancellation)?
    else {
        return Ok(None);
    };
    let mut insertion = BoundedReplacement::new();
    let Some(existing_body) = source.get(body_span.start..body_span.end) else {
        return Ok(None);
    };
    let body_is_whitespace = is_whitespace_cancellable(existing_body, cancellation)?;
    let body_ends_with_line_break = existing_body.ends_with(['\r', '\n']);
    if body_is_whitespace && !existing_body.is_empty() && !body_ends_with_line_break {
        return Ok(None);
    }
    if !body_is_whitespace && !body_ends_with_line_break && !insertion.push_str(newline) {
        return Ok(None);
    }
    if !insertion.push_str(&indented_body) {
        return Ok(None);
    }
    if !source[body_span.end..].starts_with(['\r', '\n']) && !insertion.push_str(newline) {
        return Ok(None);
    }
    cancellation.checkpoint()?;
    Ok(Some(insertion.finish()))
}

fn trim_start_cancellable<'a>(
    input: &'a str,
    cancellation: &AnalysisCancellationToken,
) -> Result<&'a str, AnalysisCancelled> {
    let mut next_checkpoint = 0usize;
    for (offset, ch) in input.char_indices() {
        checkpoint_scan_offset(offset, &mut next_checkpoint, cancellation)?;
        if !ch.is_whitespace() {
            return Ok(&input[offset..]);
        }
    }
    cancellation.checkpoint()?;
    Ok(&input[input.len()..])
}

fn is_whitespace_cancellable(
    input: &str,
    cancellation: &AnalysisCancellationToken,
) -> Result<bool, AnalysisCancelled> {
    Ok(trim_start_cancellable(input, cancellation)?.is_empty())
}

fn write_config_cancellable(
    config: &OrderedYaml<'_>,
    value_only: bool,
    cancellation: &AnalysisCancellationToken,
) -> Result<Option<String>, AnalysisCancelled> {
    cancellation.checkpoint()?;
    let mut writer = YamlWriter::new(cancellation);
    #[cfg(test)]
    crate::test_support::record_fix_serialization();
    let result = if value_only {
        writer.write_value_fragment(0, config)
    } else {
        writer.write_entry("config", config)
    };
    match result {
        Ok(()) => writer.finish().map(Some),
        Err(WriteFailure::Cancelled) => Err(AnalysisCancelled),
        Err(WriteFailure::Limit) => Ok(None),
    }
}

fn frontmatter_body_with_indent_cancellable(
    body: &str,
    first_indent: &str,
    indent: &str,
    newline: &str,
    cancellation: &AnalysisCancellationToken,
) -> Result<Option<String>, AnalysisCancelled> {
    let mut document = BoundedReplacement::new();
    for (index, line) in body.split_inclusive('\n').enumerate() {
        checkpoint_long_slice(line, cancellation)?;
        if index > 0 && !document.push_str(newline) {
            return Ok(None);
        }
        if !document.push_str(if index == 0 { first_indent } else { indent })
            || !document.push_str(line.trim_end_matches('\n'))
        {
            return Ok(None);
        }
    }
    cancellation.checkpoint()?;
    Ok(Some(document.finish()))
}

fn frontmatter_document_cancellable(
    body: &str,
    newline: &str,
    cancellation: &AnalysisCancellationToken,
) -> Result<Option<String>, AnalysisCancelled> {
    let mut document = BoundedReplacement::new();
    if !document.push_str("---") || !document.push_str(newline) {
        return Ok(None);
    }
    for line in body.split_terminator('\n') {
        checkpoint_long_slice(line, cancellation)?;
        if !document.push_str(line) || !document.push_str(newline) {
            return Ok(None);
        }
    }
    if !document.push_str("---") || !document.push_str(newline) {
        return Ok(None);
    }
    cancellation.checkpoint()?;
    Ok(Some(document.finish()))
}

struct BoundedReplacement {
    text: String,
}

impl BoundedReplacement {
    fn new() -> Self {
        Self {
            text: String::new(),
        }
    }

    fn push_str(&mut self, value: &str) -> bool {
        let Some(required_len) = self.text.len().checked_add(value.len()) else {
            return false;
        };
        if required_len > MAX_FRONTMATTER_MIGRATION_OUTPUT_BYTES
            || self.text.try_reserve(value.len()).is_err()
        {
            return false;
        }
        self.text.push_str(value);
        true
    }

    fn finish(self) -> String {
        self.text
    }
}

fn newline_for_source_cancellable(
    source: &str,
    cancellation: &AnalysisCancellationToken,
) -> Result<&'static str, AnalysisCancelled> {
    let bytes = source.as_bytes();
    let mut next_checkpoint = 0usize;
    for index in 0..bytes.len() {
        checkpoint_scan_offset(index, &mut next_checkpoint, cancellation)?;
        match bytes[index] {
            b'\r' if bytes.get(index + 1) == Some(&b'\n') => return Ok("\r\n"),
            b'\r' => return Ok("\r"),
            b'\n' => return Ok("\n"),
            _ => {}
        }
    }
    cancellation.checkpoint()?;
    Ok("\n")
}

pub(crate) fn directive_removal_span_cancellable(
    source: &str,
    directive: SourceSpan,
    cancellation: &AnalysisCancellationToken,
) -> Result<SourceSpan, AnalysisCancelled> {
    let bytes = source.as_bytes();
    let mut line_start = directive.start;
    let mut scanned = 0usize;
    while line_start > 0 {
        if scanned.is_multiple_of(REWRITE_SCAN_CHECKPOINT_BYTES) {
            cancellation.checkpoint()?;
        }
        if matches!(bytes[line_start - 1], b'\r' | b'\n') {
            break;
        }
        line_start -= 1;
        scanned += 1;
    }

    let mut line_end = directive.end;
    scanned = 0;
    while line_end < bytes.len() {
        if scanned.is_multiple_of(REWRITE_SCAN_CHECKPOINT_BYTES) {
            cancellation.checkpoint()?;
        }
        if matches!(bytes[line_end], b'\r' | b'\n') {
            break;
        }
        line_end += 1;
        scanned += 1;
    }
    let line_end_with_newline = match bytes.get(line_end) {
        Some(b'\r') if bytes.get(line_end + 1) == Some(&b'\n') => line_end + 2,
        Some(b'\r' | b'\n') => line_end + 1,
        Some(_) | None => line_end,
    };

    let removable_line_start = if line_start == 0 && source.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        line_start
    };

    if is_whitespace_cancellable(&source[removable_line_start..directive.start], cancellation)?
        && is_whitespace_cancellable(&source[directive.end..line_end], cancellation)?
    {
        Ok(SourceSpan {
            start: removable_line_start,
            end: line_end_with_newline,
        })
    } else {
        Ok(directive)
    }
}

fn checkpoint_long_slice(
    source: &str,
    cancellation: &AnalysisCancellationToken,
) -> Result<(), AnalysisCancelled> {
    for _ in (0..source.len()).step_by(REWRITE_SCAN_CHECKPOINT_BYTES) {
        cancellation.checkpoint()?;
    }
    cancellation.checkpoint()
}

fn checkpoint_scan_offset(
    offset: usize,
    next_checkpoint: &mut usize,
    cancellation: &AnalysisCancellationToken,
) -> Result<(), AnalysisCancelled> {
    if offset >= *next_checkpoint {
        cancellation.checkpoint()?;
        *next_checkpoint = offset.saturating_add(REWRITE_SCAN_CHECKPOINT_BYTES);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture_source_metadata_v12(source: &str) -> Option<merman_model::SemanticMetadata> {
        match merman_core::SemanticParser::new()
            .with_compatibility_policy(merman_model::config::CompatibilityPolicy::Mermaid12)
            .capture_diagram_snapshot_sync(source)
        {
            merman_core::SemanticSnapshotCapture::Snapshot(snapshot)
                if !snapshot.recovered_incomplete_directive() =>
            {
                Some(snapshot.into_parts().0)
            }
            _ => None,
        }
    }

    fn migration_fix_v12(source: &str, source_map: &SourceMap) -> Option<DiagnosticFix> {
        let control = merman_model::OperationControl::new();
        let snapshot = match merman_core::SemanticParser::new()
            .with_compatibility_policy(merman_model::config::CompatibilityPolicy::Mermaid12)
            .capture_diagram_snapshot_controlled_sync(source, &control)
            .expect("a private parse control cannot be cancelled")
        {
            merman_core::SemanticSnapshotCapture::Snapshot(snapshot)
                if !snapshot.recovered_incomplete_directive() =>
            {
                snapshot
            }
            _ => return None,
        };
        let evidence = snapshot.source_config().clone();
        let metadata = snapshot.into_parts().0;
        let cancellation = AnalysisCancellationToken::new();
        init_directives_to_frontmatter_fix_cancellable(
            source,
            source_map,
            &metadata.config,
            &evidence,
            &cancellation,
        )
        .expect("a private analysis token cannot be cancelled")
    }

    fn migration_fix(source: &str, source_map: &SourceMap) -> Option<DiagnosticFix> {
        let metadata = crate::test_support::capture_source_metadata(source)?;
        init_directives_to_frontmatter_fix(source, source_map, &metadata.config)
    }

    fn apply_fix(source: &str, fix: &DiagnosticFix) -> String {
        let mut edited = source.to_string();
        let mut edits = fix.edits.iter().cloned().collect::<Vec<_>>();
        edits.sort_by(|left, right| {
            right
                .span
                .byte_start
                .cmp(&left.span.byte_start)
                .then_with(|| right.span.byte_end.cmp(&left.span.byte_end))
        });

        for edit in edits {
            edited.replace_range(edit.span.byte_start..edit.span.byte_end, &edit.replacement);
        }

        edited
    }

    #[test]
    fn init_directive_migration_observes_cancellation_during_fix_construction() {
        let mut source = "%%{ init: { theme: 'dark' } }%%\n".repeat(64);
        source.push_str("flowchart TD\nA-->B\n");
        let source_map = SourceMap::new(source.as_str());
        let config = MermaidConfig::from_value(serde_json::json!({ "theme": "dark" }));
        let cancellation = AnalysisCancellationToken::new();
        cancellation.cancel_after_checkpoints(8);

        assert!(matches!(
            init_directives_to_frontmatter_fix_cancellable(
                &source,
                &source_map,
                &config,
                &crate::test_support::capture_source_config_evidence(&source),
                &cancellation,
            ),
            Err(AnalysisCancelled)
        ));
    }

    #[test]
    fn init_directive_limit_scan_observes_cancellation() {
        let mut source = "%%{ init: { theme: 'dark' } }%%\n".repeat(512);
        source.push_str("flowchart TD\nA-->B\n");
        let source_map = SourceMap::new(source.as_str());
        let config = MermaidConfig::from_value(serde_json::json!({ "theme": "dark" }));
        let cancellation = AnalysisCancellationToken::new();
        cancellation.cancel_after_checkpoints(2);

        assert!(matches!(
            init_directives_to_frontmatter_fix_cancellable(
                &source,
                &source_map,
                &config,
                &crate::test_support::capture_source_config_evidence(&source),
                &cancellation,
            ),
            Err(AnalysisCancelled)
        ));
    }

    #[test]
    fn frontmatter_migration_skips_oversized_existing_frontmatter() {
        let oversized = "x".repeat(MAX_FRONTMATTER_MIGRATION_INPUT_BYTES + 1);
        let source = format!("---\nnotes: {oversized}\n---\nflowchart TD\nA-->B\n");
        let source_map = SourceMap::new(source.as_str());

        let fix = frontmatter_config_fix(
            &source,
            &source_map,
            serde_json::json!({ "theme": "dark" }),
            Vec::new(),
            "Add frontmatter config",
        );

        assert!(fix.is_none());
    }

    #[test]
    fn frontmatter_migration_skips_indent_amplified_output() {
        let indent = " ".repeat(32 * 1024);
        let source =
            format!("{indent}---\n{indent}title: Demo\n{indent}---\nflowchart TD\nA-->B\n");
        let source_map = SourceMap::new(source.as_str());
        let config = Value::Object(
            (0..96)
                .map(|index| (format!("setting_{index}"), Value::Bool(true)))
                .collect(),
        );

        let fix = frontmatter_config_fix(
            &source,
            &source_map,
            config,
            Vec::new(),
            "Add frontmatter config",
        );

        assert!(fix.is_none());
    }

    fn assert_only_crlf_newlines(text: &str) {
        let bytes = text.as_bytes();
        for (index, byte) in bytes.iter().enumerate() {
            if *byte == b'\n' {
                assert!(index > 0 && bytes[index - 1] == b'\r');
            }
        }
    }

    fn assert_only_bare_cr_newlines(text: &str) {
        assert!(text.contains('\r'));
        assert!(!text.contains('\n'), "{text:?}");
    }

    #[test]
    fn init_directive_migration_inserts_frontmatter_and_removes_directive_line() {
        let source = "%%{ init: {\"theme\":\"dark\"} }%%\nflowchart TD\nA-->B\n";
        let source_map = SourceMap::new(source);

        let fix = migration_fix(source, &source_map).expect("migration fix");
        let edited = apply_fix(source, &fix);

        assert!(fix.is_preferred);
        assert!(edited.starts_with("---\nconfig:\n"));
        assert!(edited.contains("theme: dark\n"));
        assert!(!edited.contains("%%{ init"));
        assert!(edited.contains("flowchart TD\nA-->B\n"));
        assert_eq!(fix.edits.len(), 1);
    }

    #[test]
    fn init_directive_migration_keeps_bom_before_created_or_rewritten_frontmatter() {
        for source in [
            "\u{feff}%%{ init: {\"theme\":\"dark\"} }%%\nflowchart TD\nA-->B\n",
            "\u{feff}---\ntitle: Demo\nconfig:\n  theme: default\n---\n%%{ init: {\"theme\":\"dark\"} }%%\nflowchart TD\nA-->B\n",
        ] {
            let source_map = SourceMap::new(source);

            let fix = migration_fix(source, &source_map).expect("migration fix");
            let edited = apply_fix(source, &fix);

            assert!(edited.starts_with("\u{feff}---\n"), "{edited:?}");
            assert_eq!(edited.matches('\u{feff}').count(), 1);
            assert!(edited.contains("theme: dark\n"));
            assert!(!edited.contains("%%{ init"));
        }
    }

    #[test]
    fn init_directive_migration_preserves_existing_frontmatter_fields() {
        let source = "---\ntitle: Demo\ncustom: keep\nconfig:\n  theme: default\n---\n%%{ init: {\"theme\":\"dark\"} }%%\nflowchart TD\nA-->B\n";
        let source_map = SourceMap::new(source);

        let fix = migration_fix(source, &source_map).expect("migration fix");
        let edited = apply_fix(source, &fix);

        assert!(edited.starts_with("---\ntitle: Demo\ncustom: keep\nconfig:\n"));
        assert!(edited.contains("theme: dark\n"));
        assert!(!edited.contains("%%{ init"));
        assert_eq!(fix.edits.len(), 2);
    }

    #[test]
    fn yaml_rewrite_preserves_values_order_and_document_shape() {
        assert_eq!(
            Value::Object(
                parse_frontmatter_yaml_fields("value: \u{a0}42").expect("parse YAML scalar"),
            ),
            serde_json::json!({ "value": "\u{a0}42" })
        );
        let source = concat!(
            "---\nconfig:\n  themeVariables:\n    authored:\n",
            "      quoted_true: 'true'\n",
            "      quoted_null: 'null'\n",
            "      quoted_number: '001'\n",
            "      nbsp_number: '\u{a0}42'\n",
            "      null_value: null\n",
            "      multiline: \"first line\\nsecond line\"\n",
            "      ordered_first: first\n",
            "      ordered_second: second\n",
            "---\n%%{ init: {theme: 'dark'} }%%\nflowchart TD\nA-->B\n",
        );
        let source_map = SourceMap::new(source);
        let config = serde_json::json!({
            "themeVariables": { "authored": {
                "quoted_true": "true",
                "quoted_null": "null",
                "quoted_number": "001",
                "nbsp_number": "\u{a0}42",
                "null_value": null,
                "multiline": "first line\nsecond line",
                "ordered_first": "first",
                "ordered_second": "second"
            } },
            "theme": "dark"
        });

        let fix = migration_fix(source, &source_map).expect("migration fix");
        let edited = apply_fix(source, &fix);
        let frontmatter = split_frontmatter_block(&edited).expect("generated frontmatter");
        let document = &edited[frontmatter.full.start..frontmatter.full.end];
        let body = frontmatter.dedented_body.as_ref();
        let fields = parse_frontmatter_yaml_fields(body).expect("parse generated frontmatter");

        assert_eq!(fields.get("config"), Some(&config));
        assert!(document.starts_with("---\n"));
        assert!(document.ends_with("---\n"));
        assert!(!document.ends_with("---\n\n"));
        assert_eq!(document.matches("---").count(), 2);

        for key in ["quoted_true", "quoted_null", "quoted_number"] {
            let line = body
                .lines()
                .find(|line| line.trim_start().starts_with(&format!("{key}:")))
                .expect("serialized string field");
            let value = line
                .split_once(':')
                .map(|(_, value)| value.trim())
                .expect("serialized scalar value");
            assert!(
                (value.starts_with('\'') && value.ends_with('\''))
                    || (value.starts_with('"') && value.ends_with('"')),
                "ambiguous YAML string must remain quoted: {line}"
            );
        }

        let ordered_keys = [
            "quoted_true:",
            "quoted_null:",
            "quoted_number:",
            "nbsp_number:",
            "null_value:",
            "multiline:",
            "ordered_first:",
            "ordered_second:",
        ];
        let positions = ordered_keys.map(|key| body.find(key).expect("serialized key position"));
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn init_directive_migration_preserves_crlf_when_creating_frontmatter() {
        let source = "%%{ init: {\"theme\":\"dark\"} }%%\r\nflowchart TD\r\nA-->B\r\n";
        let source_map = SourceMap::new(source);

        let fix = migration_fix(source, &source_map).expect("migration fix");
        let edited = apply_fix(source, &fix);

        assert!(edited.starts_with("---\r\nconfig:\r\n"));
        assert!(edited.contains("theme: dark\r\n"));
        assert!(!edited.contains("%%{ init"));
        assert_only_crlf_newlines(&edited);
    }

    #[test]
    fn init_directive_migration_preserves_crlf_when_inserting_config() {
        for (existing, retained) in [
            (
                "title: 图\r\ncustom: keep\r\n",
                "title: 图\r\ncustom: keep\r\n",
            ),
            ("\r\n", ""),
        ] {
            let source = format!(
                "---\r\n{existing}---\r\n%%{{ init: {{\"theme\":\"dark\"}} }}%%\r\nflowchart TD\r\nA-->B\r\n"
            );
            let source_map = SourceMap::new(source.as_str());
            let fix = migration_fix(&source, &source_map).expect("migration fix");
            let insertion = fix
                .edits
                .iter()
                .find(|edit| edit.span.byte_start == edit.span.byte_end)
                .expect("frontmatter insertion");
            assert_eq!(
                source_map.byte_offset_for_utf16_position(insertion.span.lsp_range.start),
                Some(insertion.span.byte_start),
            );

            let edited = apply_fix(&source, &fix);
            let expected = format!("---\r\n{retained}config:\r\n  theme: dark\r\n---\r\n");
            assert!(edited.starts_with(&expected), "{edited:?}");
            assert!(!edited.contains("%%{ init"));
            assert_only_crlf_newlines(&edited);
        }
    }

    #[test]
    fn init_directive_migration_preserves_crlf_when_rewriting_config() {
        let source = "---\r\ntitle: Demo\r\nconfig:\r\n  theme: default\r\n---\r\n%%{ init: {\"theme\":\"dark\"} }%%\r\nflowchart TD\r\nA-->B\r\n";
        let source_map = SourceMap::new(source);

        let fix = migration_fix(source, &source_map).expect("migration fix");
        let edited = apply_fix(source, &fix);

        assert!(edited.starts_with("---\r\ntitle: Demo\r\nconfig:\r\n"));
        assert!(edited.contains("theme: dark\r\n"));
        assert!(!edited.contains("%%{ init"));
        assert_only_crlf_newlines(&edited);
    }

    #[test]
    fn init_directive_migration_preserves_bare_cr_and_bom() {
        for source in [
            "\u{feff}%%{ init: {\"theme\":\"dark\"} }%%\rflowchart TD\rA-->B\r",
            "\u{feff}---\rtitle: Demo\rcustom: keep\r---\r%%{ init: {\"theme\":\"dark\"} }%%\rflowchart TD\rA-->B\r",
            "\u{feff}---\rtitle: Demo\rconfig:\r  theme: default\r---\r%%{ init: {\"theme\":\"dark\"} }%%\rflowchart TD\rA-->B\r",
        ] {
            let source_map = SourceMap::new(source);

            let fix = migration_fix(source, &source_map).expect("migration fix");
            let edited = apply_fix(source, &fix);

            assert!(edited.starts_with("\u{feff}---\r"), "{edited:?}");
            assert_eq!(edited.matches('\u{feff}').count(), 1);
            assert!(edited.contains("theme: dark\r"));
            assert!(!edited.contains("%%{ init"));
            assert!(!edited.contains("---\r\rflowchart"), "{edited:?}");
            assert_only_bare_cr_newlines(&edited);
        }
    }

    #[test]
    fn init_directive_migration_orders_legacy_config_after_bare_cr_comments() {
        let source = concat!(
            "---\rtitle: Demo\rconfig:\r  theme: default\r---\r",
            "%% keep this comment\r",
            "%%{ init: {config: {nodeSpacing: 9, curve: 'basis'}, look: 'classic'} }%%\r",
            "flowchart TD\rA-->B\r",
        );
        let source_map = SourceMap::new(source);
        let original = crate::test_support::capture_source_metadata(source).expect("source config");

        let fix = migration_fix(source, &source_map).expect("migration fix");
        let edited = apply_fix(source, &fix);
        let migrated = crate::test_support::capture_source_metadata(&edited).expect("new config");

        assert_eq!(migrated.config.as_value(), original.config.as_value());
        assert!(
            edited.contains("  flowchart:\r    nodeSpacing: 9\r    curve: basis\r"),
            "{edited:?}"
        );
        assert!(edited.contains("%% keep this comment\r"));
        assert_only_bare_cr_newlines(&edited);
    }

    #[test]
    fn init_directive_migration_counts_json5_depth_after_comments() {
        let config = format!(
            "{}0{}",
            "[".repeat(MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH),
            "]".repeat(MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH),
        );
        for comment in ["/* \" */", "// \"\u{2028}"] {
            let source = format!(
                "%%{{ init: {{ theme: 'dark', ignored: {comment}{config} }} }}%%\nflowchart TD\nA-->B\n",
            );
            let source_map = SourceMap::new(source.as_str());
            let original = crate::test_support::capture_source_metadata(&source)
                .expect("source parser accepts the directive");
            assert_eq!(
                original.config.get("theme").and_then(Value::as_str),
                Some("dark")
            );
            assert!(migration_fix(&source, &source_map).is_none(), "{comment:?}");
        }

        let brackets = "[".repeat(MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH);
        let source =
            format!("%%{{ init: {{ /* {brackets} */ theme: 'dark' }} }}%%\nflowchart TD\nA-->B\n",);
        let source_map = SourceMap::new(source.as_str());
        assert!(migration_fix(&source, &source_map).is_some());
    }

    #[test]
    fn init_directive_migration_inserts_config_beside_deep_metadata_with_alias_order() {
        let depth = MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH + 1;
        let existing = format!(
            "---\nnotes: {}0{}\nlayoutDefaults: &opts {{nodeSpacing: 9, curve: basis}}\nflowchart-v2: *opts",
            "[".repeat(depth),
            "]".repeat(depth),
        );
        let source =
            format!("{existing}\n---\n%%{{ init: {{theme: 'dark'}} }}%%\nflowchart TD\nA-->B\n");
        let source_map = SourceMap::new(source.as_str());
        let original = capture_source_metadata_v12(&source).expect("source config");
        let fix =
            migration_fix_v12(&source, &source_map).expect("insert-only configuration migration");
        let edited = apply_fix(&source, &fix);
        let migrated = capture_source_metadata_v12(&edited).expect("new config");

        assert_eq!(migrated.config.as_value(), original.config.as_value());
        assert!(
            edited.starts_with(&format!("{existing}\nconfig:\n")),
            "{edited}"
        );
        assert!(edited.contains("  flowchart:\n    nodeSpacing: 9\n    curve: basis\n"));
        assert!(!edited.contains("%%{"));
    }

    #[test]
    fn init_directive_migration_skips_nonappendable_yaml() {
        let depth = MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH + 1;
        let deep = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        for existing in [
            format!("{{notes: {deep}}}"),
            format!("- {deep}"),
            format!("notes: {deep}\n..."),
            format!("  notes: {deep}"),
            String::from("null"),
            String::from("..."),
            String::from("title: |+\n  original title"),
            String::from("   "),
        ] {
            let source = format!(
                "---\n{existing}\n---\n%%{{ init: {{theme: 'dark'}} }}%%\nflowchart TD\nA-->B\n"
            );
            let original =
                crate::test_support::capture_source_metadata(&source).expect("original source");
            assert_eq!(original.config.get_str("theme"), Some("dark"));
            let source_map = SourceMap::new(source.as_str());
            assert!(
                migration_fix(&source, &source_map).is_none(),
                "{existing:?}"
            );
        }
    }

    #[test]
    fn init_directive_migration_skips_non_idempotent_insertions() {
        let depth = MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH + 1;
        let notes = format!("notes: {}0{}", "[".repeat(depth), "]".repeat(depth));
        for (existing, init, slot, value) in [
            (
                "flowchart-v2: {subGraphTitleMargin: [{top: 10, bottom: 20}]}",
                "{theme: 'dark'}",
                "/flowchart/subGraphTitleMargin",
                serde_json::json!([{"top": 10, "bottom": 20}]),
            ),
            (
                "displayMode: compact",
                "{gantt: {displayMode: 'accurate'}}",
                "/gantt/displayMode",
                serde_json::json!("accurate"),
            ),
        ] {
            let source = format!(
                "---\n{notes}\n{existing}\n---\n%%{{ init: {init} }}%%\nflowchart TD\nA-->B\n"
            );
            let original =
                crate::test_support::capture_source_metadata(&source).expect("original source");
            assert_eq!(original.config.as_value().pointer(slot), Some(&value));
            let source_map = SourceMap::new(source.as_str());
            assert!(migration_fix(&source, &source_map).is_none(), "{existing}");
        }
    }

    #[test]
    fn init_directive_migration_keeps_safe_insertions_without_compatibility_routes() {
        for (indent, existing) in [
            ("", ""),
            ("", "title: Example"),
            ("", "displayMode: compact"),
            ("  ", "  title: Indented"),
        ] {
            let source = format!(
                "{indent}---\n{existing}\n{indent}---\n%%{{ init: {{theme: 'dark'}} }}%%\nflowchart TD\nA-->B\n"
            );
            let source_map = SourceMap::new(source.as_str());
            let original =
                crate::test_support::capture_source_metadata(&source).expect("original source");
            let fix = migration_fix(&source, &source_map).expect("safe insertion");
            let edited = apply_fix(&source, &fix);
            let migrated =
                crate::test_support::capture_source_metadata(&edited).expect("edited source");
            assert_eq!(migrated.config.as_value(), original.config.as_value());
            assert_eq!(migrated.title, original.title);
            assert!(!edited.contains("%%{"));
        }
    }

    #[test]
    fn init_directive_migration_skips_an_exhausted_compatibility_projection() {
        let depth = MAX_FRONTMATTER_MIGRATION_NESTING_DEPTH + 1;
        let deep = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        let source = format!(
            "---\nflowchart-v2: {{subGraphTitleMargin: {{top: {deep}}}}}\n---\n\
             %%{{ init: {{flowchart: {{subGraphTitleMargin: {{top: 12}}}}}} }}%%\nflowchart TD\nA-->B\n"
        );
        let original =
            crate::test_support::capture_source_metadata(&source).expect("original source");
        assert_eq!(
            original
                .config
                .as_value()
                .pointer("/flowchart/subGraphTitleMargin/top"),
            Some(&serde_json::json!(12)),
        );
        let source_map = SourceMap::new(source.as_str());
        assert!(migration_fix(&source, &source_map).is_none());
    }

    #[test]
    fn init_directive_migration_inserts_config_without_dropping_frontmatter_comments() {
        let source = "---\n# keep rationale\ntitle: Demo\ncustom: keep\n---\n%%{ init: {\"theme\":\"dark\"} }%%\nflowchart TD\nA-->B\n";
        let source_map = SourceMap::new(source);

        let fix = migration_fix(source, &source_map).expect("migration fix");
        let edited = apply_fix(source, &fix);

        assert!(edited.starts_with("---\n# keep rationale\ntitle: Demo\ncustom: keep\nconfig:\n"));
        assert!(edited.contains("theme: dark\n"));
        assert!(!edited.contains("%%{ init"));
        assert_eq!(edited.matches("# keep rationale").count(), 1);
        assert_eq!(fix.edits.len(), 2);
    }

    #[test]
    fn init_directive_migration_rewrites_only_the_existing_config_value() {
        for newline in ["\n", "\r\n", "\r"] {
            for value in ["", "  ", " {}", "\n    theme: default  "] {
                let before =
                    "\u{feff}  ---\n  # keep rationale\n  'config' :".replace('\n', newline);
                let after = concat!(
                    "\n  # keep this too\n",
                    "  title: |-\n    <span title=\"雪\">🚀</span>\n",
                    "  custom: &notes {z: 1, a: 2}\n  retained: *notes\n  ---\n",
                )
                .replace('\n', newline);
                let source = format!(
                    "{before}{}{after}%%{{ init: {{theme: 'dark'}} }}%%{newline}flowchart TD{newline}A-->B{newline}",
                    value.replace('\n', newline),
                );
                let source_map = SourceMap::new(source.as_str());
                let fix = migration_fix_v12(&source, &source_map).expect("scoped config edit");
                let start = before.len();
                let end = start + value.replace('\n', newline).len();
                assert_eq!(fix.edits[0].span, source_map.span(start, end).unwrap());
                let edited = apply_fix(&source, &fix);
                assert_eq!(
                    edited,
                    format!(
                        "{before}{newline}    theme: dark{after}flowchart TD{newline}A-->B{newline}"
                    )
                );
                let original = capture_source_metadata_v12(&source).unwrap();
                let migrated = capture_source_metadata_v12(&edited).unwrap();
                assert_eq!(migrated.title, original.title);
                assert_eq!(migrated.config.as_value(), original.config.as_value());
            }
        }
    }

    #[test]
    fn init_directive_migration_keeps_indented_comments_outside_new_multiline_values() {
        let source = concat!(
            "---\nconfig: {theme: default}\n",
            "      # Keep this after the config value.\n",
            "title: Demo\n---\n",
            "%%{ init: {flowchart: {curve: \"basis\\nlinear\"}} }%%\n",
            "flowchart TD\nA-->B\n",
        );
        let original = crate::test_support::capture_source_metadata(source).unwrap();
        assert_eq!(
            original.config.get_path(&["flowchart", "curve"]),
            Some(&Value::from("basis\nlinear"))
        );
        let fix = migration_fix(source, &SourceMap::new(source)).expect("scoped config edit");
        let edited = apply_fix(source, &fix);
        let migrated = crate::test_support::capture_source_metadata(&edited).unwrap();
        assert_eq!(migrated.config, original.config, "{edited}");
        assert!(edited.contains("\n      # Keep this after the config value.\ntitle: Demo\n"));
        assert!(edited.contains("    curve: \"basis\\nlinear\"\n"));
    }

    #[test]
    fn init_directive_migration_preserves_source_excluded_from_config_admission() {
        let source = "---\nconfig:\n  custom: keep\n---\n%%{ init: {theme: 'dark'} }%%\nflowchart TD\nA-->B\n";
        let metadata = crate::test_support::capture_source_metadata(source).unwrap();
        assert_eq!(
            metadata.config.as_value(),
            &serde_json::json!({"theme": "dark"})
        );
        assert!(migration_fix(source, &SourceMap::new(source)).is_none());
    }

    #[test]
    fn init_directive_migration_protects_yaml_inside_the_config_value() {
        for value in [
            "\n  # keep rationale\n  theme: default",
            "\n  theme: default # keep rationale",
            "\n  theme: |-\n    default",
            "\n  ? [non, string, key]\n  : ignored\n  theme: default",
            " &opts {theme: default}",
            " !!map {theme: default}",
        ] {
            let source = format!(
                "---\nconfig:{value}\n---\n%%{{ init: {{theme: 'dark'}} }}%%\nflowchart TD\nA-->B\n"
            );
            let source_map = SourceMap::new(source.as_str());
            assert!(migration_fix(&source, &source_map).is_none(), "{value:?}");
        }
    }

    #[test]
    fn init_directive_migration_preserves_complex_keys_outside_config() {
        for prefix in [
            "? [non, string, key]\n: ignored\n",
            "[non, string, key]: ignored\n",
            "metadata:\n  [non, string, key]: ignored\n",
        ] {
            let source = format!(
                "---\n{prefix}config: {{theme: default}}\n---\n%%{{ init: {{theme: 'dark'}} }}%%\nflowchart TD\nA-->B\n"
            );
            let source_map = SourceMap::new(source.as_str());
            let fix = migration_fix(&source, &source_map).expect("scoped config edit");
            assert_eq!(
                apply_fix(&source, &fix),
                format!("---\n{prefix}config:\n  theme: dark\n---\nflowchart TD\nA-->B\n")
            );
        }
    }

    #[test]
    fn init_directive_migration_keeps_root_compatibility_values_in_place() {
        let header =
            "---\nflowchart-v2: {nodeSpacing: 9, curve: basis} # keep\ndisplayMode: compact\n";
        let source = format!(
            "{header}config: {{theme: default}}\n---\n%%{{ init: {{theme: 'dark'}} }}%%\nflowchart TD\nA-->B\n"
        );
        let source_map = SourceMap::new(source.as_str());
        let fix = migration_fix(&source, &source_map).expect("compatible config edit");
        let edited = apply_fix(&source, &fix);
        let original = crate::test_support::capture_source_metadata(&source).unwrap();
        let migrated = crate::test_support::capture_source_metadata(&edited).unwrap();
        assert!(edited.starts_with(header));
        assert_eq!(migrated.config.as_value(), original.config.as_value());
        assert!(edited.contains("  flowchart:\n    nodeSpacing: 9\n    curve: basis\n"));

        for header in [
            "flowchart-v2: {subGraphTitleMargin: [{top: 10, bottom: 20}]}",
            "displayMode: compact",
        ] {
            let source = format!(
                "---\n{header}\nconfig: {{theme: default}}\n---\n%%{{ init: {{theme: 'dark', gantt: {{displayMode: 'accurate'}}}} }}%%\nflowchart TD\nA-->B\n"
            );
            let source_map = SourceMap::new(source.as_str());
            assert!(migration_fix(&source, &source_map).is_none(), "{header}");
        }
    }

    #[test]
    fn init_directive_migration_preserves_effective_diagram_config() {
        let source = concat!(
            "---\nconfig:\n  flowchart:\n    curve: basis\n    diagramPadding: 8\n",
            "    subGraphTitleMargin:\n      - 1\n      - top: 10\n        bottom: 20\n  look: classic\n",
            "custom:\n  - zebra: true\n    alpha: null\n---\n",
            "%%{ initialize: {\"theme\":\"dark\",\"flowchart\":{\"htmlLabels\":false,\"curve\":\"linear\",",
            "\"subGraphTitleMargin\":[1,2,{\"bottom\":20,\"top\":10}]}} }%%\n",
            "%%{ init: {\"fontSize\":16,\"flowchart\":{\"nodeSpacing\":20,\"htmlLabels\":true}} }%%\n",
            "flowchart TD\nA-->B\n",
        );
        let source_map = SourceMap::new(source);
        let original =
            crate::test_support::capture_source_metadata(source).expect("original metadata");

        let fix = migration_fix(source, &source_map).expect("migration fix");
        let edited = apply_fix(source, &fix);
        let migrated =
            crate::test_support::capture_source_metadata(&edited).expect("migrated metadata");

        assert_eq!(migrated.config.as_value(), original.config.as_value());
        assert_eq!(
            migrated
                .config
                .as_value()
                .pointer("/flowchart/subGraphTitleMargin"),
            Some(&serde_json::json!([1, {"top": 10, "bottom": 20}, 2, {"bottom": 20, "top": 10}]))
        );
        assert!(!edited.contains("%%{"));
        let ordered_keys = [
            "flowchart:",
            "curve:",
            "diagramPadding:",
            "subGraphTitleMargin:",
            "htmlLabels:",
            "nodeSpacing:",
            "look:",
            "theme:",
            "fontSize:",
            "custom:",
            "zebra:",
            "alpha:",
        ];
        let positions = ordered_keys.map(|key| edited.find(key).expect("serialized key position"));
        assert!(
            positions.windows(2).all(|pair| pair[0] < pair[1]),
            "{edited}"
        );
        let tops: Vec<_> = edited.match_indices("top:").map(|(pos, _)| pos).collect();
        let bottoms: Vec<_> = edited
            .match_indices("bottom:")
            .map(|(pos, _)| pos)
            .collect();
        assert!(
            matches!((tops.as_slice(), bottoms.as_slice()), ([t1, t2], [b1, b2]) if t1 < b1 && b1 < b2 && b2 < t2),
            "{edited}"
        );
    }

    #[test]
    fn init_directive_migration_updates_indented_frontmatter_with_core_semantics() {
        let source = "  ---\n  title: Demo\n  config:\n    theme: default\n  ---\n%%{ init: {\"theme\":\"dark\"} }%%\nflowchart TD\nA-->B\n";
        let source_map = SourceMap::new(source);
        let original =
            crate::test_support::capture_source_metadata(source).expect("original metadata");

        let fix = migration_fix(source, &source_map).expect("migration fix");
        let edited = apply_fix(source, &fix);
        let migrated =
            crate::test_support::capture_source_metadata(&edited).expect("migrated metadata");

        assert!(edited.starts_with("  ---\n"));
        assert!(!edited.starts_with("---\n  ---\n"));
        assert_eq!(edited.matches("title: Demo").count(), 1);
        assert!(!edited.contains("%%{ init"));
        assert_eq!(migrated.config.as_value(), original.config.as_value());
        assert_eq!(migrated.title.as_deref(), Some("Demo"));
    }
}
