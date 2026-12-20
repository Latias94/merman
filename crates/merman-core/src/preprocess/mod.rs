mod comments;
mod config_policy;
pub mod directives;

#[cfg(feature = "lean-presentation")]
mod full;

#[cfg(feature = "lean-presentation")]
pub(crate) use full::preprocess_diagram_with_known_type_and_directive_recovery_controlled;
#[cfg(all(feature = "compat-json", feature = "editor-facts"))]
pub(crate) use full::preprocess_diagram_with_known_type_and_directive_recovery_evidence_controlled;
#[cfg(feature = "lean-presentation")]
pub use full::{preprocess_diagram, preprocess_diagram_with_known_type};

#[cfg(feature = "editor-facts")]
mod editor;
#[cfg(feature = "editor-facts")]
mod rewrite_order;
#[cfg(feature = "editor-facts")]
mod source_config;
mod source_edit_map;

#[cfg(feature = "editor-facts")]
pub(crate) use merman_core_preprocess::SourceConfigPath;
#[cfg(feature = "editor-facts")]
#[doc(hidden)]
pub use rewrite_order::{
    FrontmatterConfigReplacement, FrontmatterInsertOrder, FrontmatterRewrite,
    SourceConfigRewriteOrder, source_config_rewrite_order_controlled,
};
#[cfg(feature = "editor-facts")]
pub use source_config::{
    FrontmatterSourceEvidence, SourceAppearanceDeclaration, SourceAppearanceSummary,
    SourceConfigEvidence, SourceConfigKeyEvidence, SourceConfigOrigin, SourceDirectiveEvidence,
};
pub use source_edit_map::PreprocessedSource;

use comments::remove_mermaid_comments_controlled;
#[cfg(feature = "editor-facts")]
use config_policy::append_directive_evidence;
#[cfg(feature = "editor-facts")]
use config_policy::append_frontmatter_evidence;
use config_policy::process_frontmatter_controlled;
#[cfg(any(
    feature = "diagram-agentflow",
    feature = "lean-flowchart",
    feature = "diagram-swimlane"
))]
pub(crate) use config_policy::validate_configured_grid;
pub(crate) use config_policy::validate_grid_for_parser;
use config_policy::{
    DiagramTypeDetector, FrontmatterCapture, GridInitDetection, GridSource, merge_source_grid,
    process_directives_controlled, sanitize_grid_config_controlled, sanitize_grid_section,
};
#[cfg(feature = "editor-facts")]
use editor::editor_evidence_line_end;

#[cfg(feature = "editor-facts")]
use crate::EditorExpectedSyntaxKind;
use crate::{
    Error, MermaidConfig, OperationControl, OperationControlResult, Result, SourceSpan,
    diagram::CapturedPanic,
};
use merman_core_preprocess::SourceEdit;
pub(crate) use merman_core_preprocess::directives::DirectiveRecoveryMode;
use merman_core_preprocess::directives::directive_blocks_controlled;
pub use merman_core_preprocess::frontmatter::{
    FrontmatterBlock, FrontmatterBlockLocation, FrontmatterByteSpan,
    locate_frontmatter_block_controlled, split_frontmatter_block,
    split_frontmatter_block_controlled,
};
#[cfg(feature = "source-config")]
pub use merman_core_preprocess::frontmatter::{
    parse_frontmatter_yaml_fields, parse_frontmatter_yaml_fields_bounded_controlled,
    parse_frontmatter_yaml_fields_controlled,
};
#[cfg(not(feature = "source-config"))]
pub use unavailable_yaml::{
    parse_frontmatter_yaml_fields, parse_frontmatter_yaml_fields_bounded_controlled,
    parse_frontmatter_yaml_fields_controlled,
};
#[cfg(not(feature = "source-config"))]
mod unavailable_yaml;
use crate::CompatibilityPolicy;
use merman_core_preprocess::text::{
    PreprocessMarkers, cleanup_text_controlled, encode_mermaid_entities_like_upstream_controlled,
    trim_source_start_controlled,
};
use serde_json::Value;
#[cfg(feature = "editor-facts")]
use source_config::SourceAppearanceOwner;
#[cfg(test)]
use std::cell::Cell;

#[cfg(test)]
thread_local! {
    static PREPROCESS_COUNT: Cell<usize> = const { Cell::new(0) };
}

#[cfg(all(test, feature = "all-diagrams", feature = "editor-facts"))]
pub(crate) fn reset_preprocess_count() {
    PREPROCESS_COUNT.set(0);
}

#[cfg(all(test, feature = "all-diagrams", feature = "editor-facts"))]
pub(crate) fn preprocess_count() -> usize {
    PREPROCESS_COUNT.get()
}

#[derive(Debug, Clone)]
pub struct PreprocessResult<'source> {
    pub source: PreprocessedSource<'source>,
    pub title: Option<String>,
    pub config: MermaidConfig,
    pub(crate) with_comments: Option<PreprocessedSource<'source>>,
}

#[derive(Debug)]
pub(crate) struct PreprocessCaptureOutcome<'source> {
    pub(crate) outcome: PreprocessCaptureResult<'source>,
    #[cfg(feature = "editor-facts")]
    pub(crate) source_config: SourceConfigEvidence,
}

#[derive(Debug)]
pub(crate) enum PreprocessCaptureResult<'source> {
    Ready(Box<PreprocessResult<'source>>),
    Failed(Error),
    Panicked(CapturedPanic),
}

impl<'source> PreprocessCaptureOutcome<'source> {
    fn into_result(self) -> Result<PreprocessResult<'source>> {
        match self.outcome {
            PreprocessCaptureResult::Ready(result) => Ok(*result),
            PreprocessCaptureResult::Failed(error) => Err(error),
            PreprocessCaptureResult::Panicked(panic) => {
                std::panic::resume_unwind(panic.into_payload())
            }
        }
    }
}

#[cfg(feature = "editor-facts")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceConfigCaptureMode {
    Omit,
    CollectRecovery,
    Collect,
}

#[cfg(feature = "editor-facts")]
impl SourceConfigCaptureMode {
    const fn collects(self) -> bool {
        !matches!(self, Self::Omit)
    }

    const fn collects_editor(self) -> bool {
        matches!(self, Self::Collect)
    }
}

#[cfg(feature = "editor-facts")]
#[derive(Debug)]
struct LocalConfigKeyEvidence {
    path: SourceConfigPath,
    span: Option<SourceSpan>,
    rewrite_safe: bool,
}

#[derive(Clone, Copy)]
struct PreprocessPolicy {
    compatibility: CompatibilityPolicy,
    directive_recovery: DirectiveRecoveryMode,
    #[cfg_attr(not(feature = "source-config"), allow(dead_code))]
    reject_yaml_anchors: bool,
}

impl PreprocessPolicy {
    fn new(
        compatibility: CompatibilityPolicy,
        recovery: DirectiveRecoveryMode,
        site: &MermaidConfig,
        control: &OperationControl,
    ) -> Self {
        Self {
            compatibility,
            directive_recovery: versioned_directive_recovery(compatibility, recovery),
            reject_yaml_anchors: crate::config::compatibility::reject_yaml_anchors(
                compatibility,
                site,
                control,
            ),
        }
    }
}

pub(crate) fn versioned_directive_recovery(
    policy: CompatibilityPolicy,
    requested: DirectiveRecoveryMode,
) -> DirectiveRecoveryMode {
    if policy.is_mermaid_13() {
        DirectiveRecoveryMode::RecoverLine
    } else {
        requested
    }
}

impl PreprocessResult<'_> {
    pub fn code(&self) -> &str {
        self.source.text()
    }

    /// Detaches the preprocessed result from the caller's source.
    pub fn into_owned(self) -> PreprocessResult<'static> {
        PreprocessResult {
            source: self.source.into_owned(),
            title: self.title,
            config: self.config,
            with_comments: self.with_comments.map(PreprocessedSource::into_owned),
        }
    }

    pub(crate) fn unclosed_frontmatter_controlled(
        &self,
        control: &OperationControl,
    ) -> OperationControlResult<Option<Error>> {
        let code = self.code();
        let trimmed = code.trim_start();
        if !trimmed.starts_with("---") {
            return Ok(None);
        }
        let start = code.len() - trimmed.len();
        self.source.prepare_span_mapping_controlled(control)?;
        let span = self.source.try_map_span(SourceSpan::new(start, start + 3));
        Ok(Some(Error::MalformedFrontMatter { span }))
    }
}

pub(crate) fn select_family_parser_source_controlled<'source>(
    original: &str,
    mut source: PreprocessedSource<'source>,
    with_comments: Option<PreprocessedSource<'source>>,
    diagram_type: &str,
    config: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<PreprocessedSource<'source>> {
    control.checkpoint()?;
    if diagram_type == "json"
        && let Some(with_comments) = with_comments
    {
        return Ok(with_comments);
    }
    if matches!(diagram_type, "agentflow" | "eventmodeling")
        && let Some(mut with_comments) = with_comments
    {
        let max_text_size = config
            .get("maxTextSize")
            .and_then(Value::as_u64)
            .unwrap_or(50_000);
        if with_comments.text().encode_utf16().count() as u64 <= max_text_size {
            encode_mermaid_entities_like_upstream_controlled(with_comments.mapped_mut(), control)?;
            return Ok(with_comments);
        }
    }
    if cfg!(feature = "diagram-agentflow")
        && diagram_type == "agentflow"
        && !source.text().is_empty()
    {
        source.rebase_parser_start_controlled(original, control)?;
    }
    Ok(source)
}

/// Runs the common Mermaid source pipeline using only the pinned built-in detection facts.
pub(crate) fn preprocess_builtin_semantic_controlled<'source>(
    input: &'source str,
    diagram_type: Option<&str>,
    policy: CompatibilityPolicy,
    site: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<Result<PreprocessResult<'source>>> {
    preprocess_builtin_semantic_with_directive_recovery_controlled(
        input,
        diagram_type,
        DirectiveRecoveryMode::Strict,
        policy,
        site,
        control,
    )
}

pub(crate) fn preprocess_builtin_semantic_with_directive_recovery_controlled<'source>(
    input: &'source str,
    diagram_type: Option<&str>,
    directive_recovery: DirectiveRecoveryMode,
    policy: CompatibilityPolicy,
    site: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<Result<PreprocessResult<'source>>> {
    let detector = |text: &str, control: &OperationControl| {
        Ok(crate::detect::detect_builtin_controlled(text, policy, control)?.map(|fact| fact.id))
    };
    Ok(preprocess_source_capture_controlled(
        input,
        &detector,
        &|_| false,
        diagram_type,
        PreprocessPolicy::new(policy, directive_recovery, site, control),
        #[cfg(feature = "editor-facts")]
        SourceConfigCaptureMode::Omit,
        control,
    )?
    .into_result())
}

#[cfg(feature = "editor-facts")]
pub(crate) fn preprocess_builtin_semantic_with_evidence_controlled<'source>(
    input: &'source str,
    diagram_type: Option<&str>,
    editor_demand: crate::family::EditorFactsDemand,
    policy: CompatibilityPolicy,
    site: &MermaidConfig,
    control: &OperationControl,
) -> OperationControlResult<PreprocessCaptureOutcome<'source>> {
    let detector = |text: &str, control: &OperationControl| {
        Ok(crate::detect::detect_builtin_controlled(text, policy, control)?.map(|fact| fact.id))
    };
    preprocess_source_capture_controlled(
        input,
        &detector,
        &|_| false,
        diagram_type,
        PreprocessPolicy::new(policy, DirectiveRecoveryMode::RecoverLine, site, control),
        if editor_demand.captures_rich() {
            SourceConfigCaptureMode::Collect
        } else {
            SourceConfigCaptureMode::CollectRecovery
        },
        control,
    )
}

fn preprocess_source_capture_controlled<'source>(
    input: &'source str,
    detector: &DiagramTypeDetector<'_>,
    admits_extension: &dyn Fn(&str) -> bool,
    diagram_type: Option<&str>,
    policy: PreprocessPolicy,
    #[cfg(feature = "editor-facts")] capture_mode: SourceConfigCaptureMode,
    control: &OperationControl,
) -> OperationControlResult<PreprocessCaptureOutcome<'source>> {
    #[cfg(test)]
    PREPROCESS_COUNT.set(PREPROCESS_COUNT.get() + 1);

    // Mermaid 12 passes the complete DiagramCode to Diagram.fromText on both public paths.
    #[cfg(feature = "editor-facts")]
    let capture_spans = capture_mode.collects();
    #[cfg(not(feature = "editor-facts"))]
    let capture_spans = false;
    let mut source = PreprocessedSource::new_controlled(input, capture_spans, control)?;
    // The cleanup passes add only newlines and single quotes. Later config and comment
    // removal passes delete text, so the original marker set covers all of their inputs.
    let markers = PreprocessMarkers::scan(input, control)?;
    let raw_json_source = diagram_type == Some("json")
        || (diagram_type.is_none()
            && policy.compatibility.is_mermaid_13()
            && looks_like_json_diagram_controlled(source.text(), control)?);
    let cleanup_markers = if raw_json_source {
        markers.without(PreprocessMarkers::TAG_OPEN)
    } else {
        markers
    };
    if cleanup_text_controlled(source.mapped_mut(), cleanup_markers, control)? {
        source.set_first_line_column_offset(1);
    }
    let frontmatter = process_frontmatter_controlled(
        source.text(),
        policy,
        &|key| diagram_type == Some(key) || admits_extension(key),
        #[cfg(feature = "editor-facts")]
        capture_mode,
        control,
    )?;
    finish_source_capture_controlled(
        (source, markers),
        frontmatter,
        detector,
        diagram_type,
        policy,
        #[cfg(feature = "editor-facts")]
        capture_mode,
        control,
    )
}

fn finish_source_capture_controlled<'source>(
    (mut source, markers): (PreprocessedSource<'source>, PreprocessMarkers),
    frontmatter: FrontmatterCapture,
    detector: &DiagramTypeDetector<'_>,
    diagram_type: Option<&str>,
    policy: PreprocessPolicy,
    #[cfg(feature = "editor-facts")] capture_mode: SourceConfigCaptureMode,
    control: &OperationControl,
) -> OperationControlResult<PreprocessCaptureOutcome<'source>> {
    #[cfg(feature = "editor-facts")]
    let capture_editor_evidence = capture_mode.collects_editor();
    #[cfg(feature = "editor-facts")]
    let mut source_config = SourceConfigEvidence::empty();
    #[cfg(feature = "editor-facts")]
    if capture_mode.collects() {
        source_config.appearance_complete = true;
    }
    #[cfg(feature = "editor-facts")]
    if capture_mode.collects() {
        if let Some(config_insert_span) = source.try_map_span(SourceSpan::new(0, 0)) {
            source_config.set_config_insert_span(config_insert_span);
        } else {
            source_config.mark_rewrite_unsafe();
        }
    }
    #[cfg(feature = "editor-facts")]
    if capture_mode.collects() {
        append_frontmatter_evidence(&source, &frontmatter, &mut source_config, control)?;
        if let (Some(full), Ok(_)) = (frontmatter.full, &frontmatter.result) {
            if let Some(construct_span) = source.try_map_span(SourceSpan::new(full.start, full.end))
            {
                source_config.appearance_capture.record(
                    &[],
                    SourceAppearanceOwner {
                        origin: SourceConfigOrigin::Frontmatter,
                        construct_span,
                    },
                );
            } else {
                source_config.appearance_complete = false;
            }
        }
    }
    let mut first_error = None;
    let (title, mut frontmatter_config, mut grid_source) = match frontmatter.result {
        Ok(processed) => {
            let grid_source = if let Some(full) = frontmatter.full {
                GridSource::capture(
                    &source,
                    processed.grid_placements,
                    0,
                    SourceSpan::new(full.start, full.end),
                    control,
                )?
            } else {
                GridSource::default()
            };
            (processed.title, processed.config, grid_source)
        }
        Err(mut error) => {
            if let Error::InvalidFrontMatterYaml { span, .. } = &mut error
                && let Some(local_span) = *span
            {
                source.prepare_span_mapping_controlled(control)?;
                *span = source.try_map_span(local_span);
            }
            control.checkpoint()?;
            #[cfg(feature = "editor-facts")]
            {
                source_config.mark_rewrite_unsafe();
                if capture_mode.collects() {
                    first_error = Some(error);
                    (None, MermaidConfig::empty_object(), GridSource::default())
                } else {
                    return Ok(PreprocessCaptureOutcome {
                        outcome: PreprocessCaptureResult::Failed(error),
                        source_config,
                    });
                }
            }
            #[cfg(not(feature = "editor-facts"))]
            return Ok(PreprocessCaptureOutcome {
                outcome: PreprocessCaptureResult::Failed(error),
            });
        }
    };
    if let Some(full) = frontmatter.full {
        #[cfg(feature = "editor-facts")]
        if capture_editor_evidence {
            let expected_end = editor_evidence_line_end(source.text(), full.end);
            source.record_global_expected_syntax(
                EditorExpectedSyntaxKind::Frontmatter,
                SourceSpan::new(full.start, expected_end),
            );
        }
        source.record_frontmatter_removal(full.start..full.end);
        source.apply_edits(vec![SourceEdit::delete(full.start..full.end)], control)?;
    }

    control.checkpoint()?;
    let is_json_after_fm = diagram_type == Some("json")
        || (diagram_type.is_none()
            && policy.compatibility.is_mermaid_13()
            && first_diagram_header_is_json_controlled(source.text(), control)?);
    let directive_blocks = if markers.contains(PreprocessMarkers::PERCENT) {
        let scan_text = if is_json_after_fm {
            &source.text()[..json_preamble_limit_controlled(source.text(), control)?]
        } else {
            source.text()
        };
        directive_blocks_controlled(scan_text, policy.directive_recovery, control)?
    } else {
        Vec::new()
    };
    let processed_directives = process_directives_controlled(
        &source,
        detector,
        directive_blocks,
        #[cfg(feature = "editor-facts")]
        capture_mode,
        first_error.is_none().then_some(policy.compatibility),
        if diagram_type.is_some() {
            GridInitDetection::KnownType
        } else {
            GridInitDetection::Detect {
                frontmatter_has_placements: frontmatter_config
                    .get_path(&["grid", "placements"])
                    .is_some(),
            }
        },
        control,
    )?;
    #[cfg(feature = "editor-facts")]
    let mut processed_directives = processed_directives;
    #[cfg(feature = "editor-facts")]
    if capture_mode.collects() {
        append_directive_evidence(&source, &processed_directives, &mut source_config, control)?;
        source_config.appearance_complete &= processed_directives.appearance_complete
            && !processed_directives.recovered_incomplete_directive
            && processed_directives.appearance_capture.map_spans(&source);
    }
    if let Some(panic) = processed_directives.panic {
        control.checkpoint()?;
        return Ok(PreprocessCaptureOutcome {
            outcome: PreprocessCaptureResult::Panicked(panic),
            #[cfg(feature = "editor-facts")]
            source_config,
        });
    }
    if let Some(error) = processed_directives.error {
        #[cfg(feature = "editor-facts")]
        source_config.mark_rewrite_unsafe();
        if first_error.is_none() {
            first_error = Some(error);
        }
    }
    if let Some(error) = first_error {
        control.checkpoint()?;
        return Ok(PreprocessCaptureOutcome {
            outcome: PreprocessCaptureResult::Failed(error),
            #[cfg(feature = "editor-facts")]
            source_config,
        });
    }
    #[cfg(feature = "editor-facts")]
    if processed_directives.recovered_incomplete_directive {
        source.mark_recovered_incomplete_directive();
    }
    #[cfg(feature = "editor-facts")]
    if capture_editor_evidence {
        for prefix in processed_directives.editor_prefixes.iter().cloned() {
            source.record_global_directive_prefix(prefix);
        }
        for removal in &processed_directives.removals {
            source.record_global_expected_syntax(
                EditorExpectedSyntaxKind::Directive,
                SourceSpan::new(removal.start, removal.end),
            );
        }
    }
    let merged_grid = merge_source_grid(
        &frontmatter_config,
        &mut grid_source,
        &processed_directives.config,
        processed_directives.grid_source,
        control,
    )?;
    source.apply_edits(
        processed_directives
            .removals
            .into_iter()
            .map(SourceEdit::delete)
            .collect(),
        control,
    )?;

    #[cfg(feature = "editor-facts")]
    if capture_mode.collects() {
        source_config.appearance_capture.merge_controlled(
            &mut frontmatter_config,
            &processed_directives.config,
            &processed_directives.appearance_capture,
            control,
        )?;
        source_config
            .appearance_capture
            .normalize_font_alias(&frontmatter_config);
    } else {
        frontmatter_config
            .deep_merge_controlled(processed_directives.config.as_value(), control)?;
    }
    #[cfg(not(feature = "editor-facts"))]
    frontmatter_config.deep_merge_controlled(processed_directives.config.as_value(), control)?;
    if let Some(grid) = merged_grid {
        frontmatter_config.set_value("grid", grid);
    }
    if frontmatter_config.get("grid").is_some() {
        let config = frontmatter_config.as_value_mut();
        if let Err(error) = sanitize_grid_section(config, &grid_source, control)? {
            #[cfg(feature = "editor-facts")]
            source_config.mark_rewrite_unsafe();
            control.checkpoint()?;
            return Ok(PreprocessCaptureOutcome {
                outcome: PreprocessCaptureResult::Failed(error),
                #[cfg(feature = "editor-facts")]
                source_config,
            });
        }
        sanitize_grid_config_controlled(config, control)?;
        // The source config policy removes double-underscore keys after shape validation.
        if let Some(placements) = config
            .pointer_mut("/grid/placements")
            .and_then(Value::as_object_mut)
        {
            placements.retain(|id, _| !id.starts_with("__"));
        }
    }

    control.checkpoint()?;
    // These families opt into Mermaid's comment-preserving parser input. Keep the existing
    // edit map with that buffer so editor byte spans and domain lexer positions remain distinct.
    let preserve_comments = match diagram_type {
        Some(diagram_type) => matches!(diagram_type, "agentflow" | "eventmodeling" | "json"),
        None => {
            let header = source
                .text()
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty() && !line.starts_with("%%"))
                .unwrap_or("");
            crate::detect::detector_agentflow(header)
                || crate::detect::detector_eventmodeling(header)
                || (policy.compatibility.is_mermaid_13() && crate::detect::detector_json(header))
        }
    };
    let with_comments = preserve_comments.then(|| source.clone());
    #[cfg(feature = "editor-facts")]
    let mut with_comments = with_comments;
    if markers.contains(PreprocessMarkers::PERCENT) {
        remove_mermaid_comments_controlled(
            &mut source,
            #[cfg(feature = "editor-facts")]
            capture_editor_evidence,
            control,
        )?;
    }
    let untrimmed_len = source.text().len();
    trim_source_start_controlled(source.mapped_mut(), control)?;
    if source.text().len() != untrimmed_len {
        source.set_first_line_column_offset(0);
    }
    #[cfg(feature = "editor-facts")]
    if let Some(with_comments) = &mut with_comments {
        with_comments.copy_global_editor_evidence_from(&source);
    }
    control.checkpoint()?;
    if markers.contains(PreprocessMarkers::ENTITY) {
        encode_mermaid_entities_like_upstream_controlled(source.mapped_mut(), control)?;
    }
    control.checkpoint()?;
    Ok(PreprocessCaptureOutcome {
        outcome: PreprocessCaptureResult::Ready(Box::new(PreprocessResult {
            source,
            title,
            config: frontmatter_config,
            with_comments,
        })),
        #[cfg(feature = "editor-facts")]
        source_config,
    })
}

fn looks_like_json_diagram_controlled(
    input: &str,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    let text = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut fm_indent: Option<usize> = None;
    let mut saw_frontmatter = false;
    let mut in_directive = false;
    for (line_no, raw_line) in text.lines().enumerate() {
        if line_no.is_multiple_of(64) {
            control.checkpoint()?;
        }
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        let lead_indent = line.len() - line.trim_start().len();
        if let Some(open_indent) = fm_indent {
            if lead_indent == open_indent && line[open_indent..].trim_end() == "---" {
                fm_indent = None;
            }
            continue;
        }
        if in_directive {
            if trimmed.contains("}%%") {
                in_directive = false;
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("%%{") {
            if !rest.contains("}%%") {
                in_directive = true;
            }
            continue;
        }
        if trimmed.starts_with("%%") {
            continue;
        }
        if !saw_frontmatter && trimmed == "---" {
            fm_indent = Some(lead_indent);
            saw_frontmatter = true;
            continue;
        }
        return Ok(crate::detect::detector_json(trimmed));
    }
    Ok(false)
}

fn first_diagram_header_is_json_controlled(
    text: &str,
    control: &OperationControl,
) -> OperationControlResult<bool> {
    let mut in_directive = false;
    for (line_no, raw_line) in text.lines().enumerate() {
        if line_no.is_multiple_of(64) {
            control.checkpoint()?;
        }
        let trimmed = raw_line.trim();
        if in_directive {
            if trimmed.contains("}%%") {
                in_directive = false;
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("%%{") {
            if !rest.contains("}%%") {
                in_directive = true;
            }
            continue;
        }
        if trimmed.starts_with("%%") {
            continue;
        }
        return Ok(crate::detect::detector_json(trimmed));
    }
    Ok(false)
}

fn json_preamble_limit_controlled(
    text: &str,
    control: &OperationControl,
) -> OperationControlResult<usize> {
    #[cfg(feature = "diagram-json")]
    {
        merman_core_structured::json::json_preamble_end_byte_controlled(text, control)
    }
    #[cfg(not(feature = "diagram-json"))]
    {
        let mut offset = 0usize;
        let mut in_directive = false;
        for (line_no, raw_line) in text.split_inclusive('\n').enumerate() {
            if line_no.is_multiple_of(64) {
                control.checkpoint()?;
            }
            let trimmed = raw_line.trim();
            if in_directive {
                offset += raw_line.len();
                if trimmed.contains("}%%") {
                    in_directive = false;
                }
                continue;
            }
            if let Some(rest) = trimmed.strip_prefix("%%{") {
                offset += raw_line.len();
                if !rest.contains("}%%") {
                    in_directive = true;
                }
                continue;
            }
            if trimmed.is_empty() || trimmed.starts_with("%%") {
                offset += raw_line.len();
                continue;
            }
            return Ok(offset + raw_line.len());
        }
        Ok(text.len())
    }
}

pub fn diagram_config_key_for_type(diagram_type: &str) -> &str {
    crate::family::config_namespace_for_diagram_type(diagram_type).unwrap_or(diagram_type)
}

#[cfg(all(test, feature = "source-config"))]
mod tests;
